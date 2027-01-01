//! OpenCL 호출. 그래픽카드 드라이버와 함께 설치된 라이브러리를 쓴다.
//!
//! 여기서만 `unsafe`를 쓰고, 풀이에 필요한 만큼만 감싼다.

use std::ffi::{CString, c_char, c_void};
use std::fmt;
use std::marker::PhantomData;
use std::ptr::{null, null_mut};

type Object = *mut c_void;

#[cfg_attr(windows, link(name = "OpenCL", kind = "raw-dylib"))]
#[cfg_attr(target_os = "macos", link(name = "OpenCL", kind = "framework"))]
unsafe extern "system" {
    fn clGetPlatformIDs(entries: u32, platforms: *mut Object, count: *mut u32) -> i32;
    fn clGetDeviceIDs(
        platform: Object,
        kind: u64,
        entries: u32,
        devices: *mut Object,
        count: *mut u32,
    ) -> i32;
    fn clGetDeviceInfo(
        device: Object,
        name: u32,
        size: usize,
        value: *mut c_void,
        written: *mut usize,
    ) -> i32;
    fn clCreateContext(
        properties: *const isize,
        count: u32,
        devices: *const Object,
        notify: *const c_void,
        data: *mut c_void,
        error: *mut i32,
    ) -> Object;
    fn clReleaseContext(context: Object) -> i32;
    fn clCreateCommandQueue(
        context: Object,
        device: Object,
        properties: u64,
        error: *mut i32,
    ) -> Object;
    fn clReleaseCommandQueue(queue: Object) -> i32;
    fn clCreateBuffer(
        context: Object,
        flags: u64,
        size: usize,
        host: *mut c_void,
        error: *mut i32,
    ) -> Object;
    fn clReleaseMemObject(buffer: Object) -> i32;
    fn clCreateProgramWithSource(
        context: Object,
        count: u32,
        strings: *const *const c_char,
        lengths: *const usize,
        error: *mut i32,
    ) -> Object;
    fn clBuildProgram(
        program: Object,
        count: u32,
        devices: *const Object,
        options: *const c_char,
        notify: *const c_void,
        data: *mut c_void,
    ) -> i32;
    fn clGetProgramBuildInfo(
        program: Object,
        device: Object,
        name: u32,
        size: usize,
        value: *mut c_void,
        written: *mut usize,
    ) -> i32;
    fn clReleaseProgram(program: Object) -> i32;
    fn clCreateKernel(program: Object, name: *const c_char, error: *mut i32) -> Object;
    fn clReleaseKernel(kernel: Object) -> i32;
    fn clSetKernelArg(kernel: Object, index: u32, size: usize, value: *const c_void) -> i32;
    fn clEnqueueNDRangeKernel(
        queue: Object,
        kernel: Object,
        dimensions: u32,
        offset: *const usize,
        global: *const usize,
        local: *const usize,
        waits: u32,
        wait_list: *const Object,
        event: *mut Object,
    ) -> i32;
    fn clEnqueueWriteBuffer(
        queue: Object,
        buffer: Object,
        blocking: u32,
        offset: usize,
        size: usize,
        data: *const c_void,
        waits: u32,
        wait_list: *const Object,
        event: *mut Object,
    ) -> i32;
    fn clEnqueueReadBuffer(
        queue: Object,
        buffer: Object,
        blocking: u32,
        offset: usize,
        size: usize,
        data: *mut c_void,
        waits: u32,
        wait_list: *const Object,
        event: *mut Object,
    ) -> i32;
    fn clEnqueueFillBuffer(
        queue: Object,
        buffer: Object,
        pattern: *const c_void,
        pattern_size: usize,
        offset: usize,
        size: usize,
        waits: u32,
        wait_list: *const Object,
        event: *mut Object,
    ) -> i32;
    fn clEnqueueMapBuffer(
        queue: Object,
        buffer: Object,
        blocking: u32,
        flags: u64,
        offset: usize,
        size: usize,
        waits: u32,
        wait_list: *const Object,
        event: *mut Object,
        error: *mut i32,
    ) -> *mut c_void;
    fn clEnqueueUnmapMemObject(
        queue: Object,
        buffer: Object,
        mapped: *mut c_void,
        waits: u32,
        wait_list: *const Object,
        event: *mut Object,
    ) -> i32;
    fn clFlush(queue: Object) -> i32;
    fn clFinish(queue: Object) -> i32;
    fn clGetEventProfilingInfo(
        event: Object,
        name: u32,
        size: usize,
        value: *mut c_void,
        written: *mut usize,
    ) -> i32;
    fn clReleaseEvent(event: Object) -> i32;
}

const DEVICE_TYPE_GPU: u64 = 1 << 2;
const DEVICE_MAX_WORK_GROUP_SIZE: u32 = 0x1004;
const DEVICE_MAX_MEM_ALLOC_SIZE: u32 = 0x1010;
const DEVICE_GLOBAL_MEM_SIZE: u32 = 0x101F;
const DEVICE_LOCAL_MEM_SIZE: u32 = 0x1023;
const DEVICE_NAME: u32 = 0x102B;
const DRIVER_VERSION: u32 = 0x102D;
const CONTEXT_PLATFORM: isize = 0x1084;
const QUEUE_PROFILING_ENABLE: u64 = 1 << 1;
const MEM_READ_WRITE: u64 = 1 << 0;
const MEM_ALLOC_HOST_PTR: u64 = 1 << 4;
const MAP_READ_WRITE: u64 = 0b11;
const PROGRAM_BUILD_LOG: u32 = 0x1183;
const PROFILING_COMMAND_START: u32 = 0x1282;
const PROFILING_COMMAND_END: u32 = 0x1283;

/// OpenCL이 돌려준 오류.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ClError {
    /// 실패한 함수.
    call: &'static str,
    code: i32,
    /// 번역 오류의 내용처럼 더 알려 줄 것.
    detail: String,
}

impl fmt::Display for ClError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} 실패 (OpenCL 오류 {})", self.call, self.code)?;
        if self.detail.is_empty() {
            return Ok(());
        }
        write!(f, ": {}", self.detail)
    }
}

impl std::error::Error for ClError {}

fn check(call: &'static str, code: i32) -> Result<(), ClError> {
    if code == 0 {
        return Ok(());
    }
    Err(ClError {
        call,
        code,
        detail: String::new(),
    })
}

/// 그래픽카드 하나와 그 명령 대기열. 명령은 넣은 순서대로 실행된다.
pub(crate) struct Device {
    id: Object,
    context: Object,
    queue: Object,
    pub(crate) name: String,
    pub(crate) driver: String,
    pub(crate) memory: u64,
    /// 버퍼 하나의 최대 크기.
    pub(crate) max_buffer: u64,
    pub(crate) local_memory: u64,
    pub(crate) max_group: usize,
}

// SAFETY: OpenCL 1.1부터 `clSetKernelArg`를 뺀 모든 함수는 여러 스레드에서 불러도 된다. 커널
// 인자는 `&mut Kernel`로만 바꾼다.
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

impl Device {
    /// 첫 번째 그래픽카드를 연다. `timed`면 명령마다 걸린 시간을 잴 수 있다.
    pub(crate) fn open(timed: bool) -> Result<Device, ClError> {
        let mut count = 0;
        // SAFETY: 개수만 묻는다.
        check("clGetPlatformIDs", unsafe {
            clGetPlatformIDs(0, null_mut(), &mut count)
        })?;
        let mut platforms = vec![null_mut(); count as usize];
        // SAFETY: `platforms`에는 `count`개가 들어간다.
        check("clGetPlatformIDs", unsafe {
            clGetPlatformIDs(count, platforms.as_mut_ptr(), null_mut())
        })?;
        let found = platforms.iter().find_map(|&platform| {
            let mut id = null_mut();
            // SAFETY: `id`에는 하나가 들어간다.
            let code = unsafe { clGetDeviceIDs(platform, DEVICE_TYPE_GPU, 1, &mut id, null_mut()) };
            (code == 0).then_some((platform, id))
        });
        let Some((platform, id)) = found else {
            return Err(ClError {
                call: "clGetDeviceIDs",
                code: -1,
                detail: "OpenCL을 쓸 수 있는 그래픽카드가 없습니다".to_string(),
            });
        };
        let properties = [CONTEXT_PLATFORM, platform as isize, 0];
        let mut error = 0;
        // SAFETY: `properties`는 0으로 끝나고 `id`는 방금 찾은 장치다.
        let context =
            unsafe { clCreateContext(properties.as_ptr(), 1, &id, null(), null_mut(), &mut error) };
        check("clCreateContext", error)?;
        let properties = if timed { QUEUE_PROFILING_ENABLE } else { 0 };
        // SAFETY: 문맥과 장치는 살아 있다.
        let queue = unsafe { clCreateCommandQueue(context, id, properties, &mut error) };
        check("clCreateCommandQueue", error)?;
        Ok(Device {
            id,
            context,
            queue,
            name: text(id, DEVICE_NAME)?,
            driver: text(id, DRIVER_VERSION)?,
            memory: number(id, DEVICE_GLOBAL_MEM_SIZE)?,
            max_buffer: number(id, DEVICE_MAX_MEM_ALLOC_SIZE)?,
            local_memory: number(id, DEVICE_LOCAL_MEM_SIZE)?,
            max_group: number(id, DEVICE_MAX_WORK_GROUP_SIZE)? as usize,
        })
    }

    /// 0으로 채운 버퍼.
    pub(crate) fn zeroed<T: Plain>(&self, len: usize) -> Result<Buffer<T>, ClError> {
        let buffer = self.buffer::<T>(len, 0)?;
        // 맥의 clEnqueueFillBuffer는 성공했다고 답하고도 버퍼를 다 비우지 않을 때가 있다. 0을 직접 쓴다.
        if cfg!(target_os = "macos") {
            self.write_zeros(&buffer)?;
            return Ok(buffer);
        }
        let zero = 0u32;
        // SAFETY: 버퍼의 크기는 4의 배수이고 채우는 범위는 버퍼 전체다.
        check("clEnqueueFillBuffer", unsafe {
            clEnqueueFillBuffer(
                self.queue,
                buffer.object,
                (&raw const zero).cast(),
                4,
                0,
                buffer.bytes(),
                0,
                null(),
                null_mut(),
            )
        })?;
        Ok(buffer)
    }

    fn write_zeros<T: Plain>(&self, buffer: &Buffer<T>) -> Result<(), ClError> {
        let zeros = vec![0u8; buffer.bytes().min(64 << 20)];
        for offset in (0..buffer.bytes()).step_by(zeros.len()) {
            let len = zeros.len().min(buffer.bytes() - offset);
            // SAFETY: 쓰는 범위는 버퍼 안이고, `zeros`를 다 읽을 때까지 기다린다.
            check("clEnqueueWriteBuffer", unsafe {
                clEnqueueWriteBuffer(
                    self.queue,
                    buffer.object,
                    1,
                    offset,
                    len,
                    zeros.as_ptr().cast(),
                    0,
                    null(),
                    null_mut(),
                )
            })?;
        }
        Ok(())
    }

    /// `data`를 담은 버퍼. 비어 있어도 만들 수 있게 한 칸은 잡는다.
    pub(crate) fn upload<T: Plain>(&self, data: &[T]) -> Result<Buffer<T>, ClError> {
        let buffer = self.zeroed(data.len())?;
        self.write(&buffer, 0, data)?;
        self.finish()?;
        Ok(buffer)
    }

    fn buffer<T: Plain>(&self, len: usize, flags: u64) -> Result<Buffer<T>, ClError> {
        // 4바이트씩 채울 수 있게 올림한다.
        let bytes = (len * size_of::<T>()).next_multiple_of(4).max(4);
        let mut error = 0;
        // SAFETY: 호스트 메모리를 넘기지 않는다.
        let object = unsafe {
            clCreateBuffer(
                self.context,
                MEM_READ_WRITE | flags,
                bytes,
                null_mut(),
                &mut error,
            )
        };
        check("clCreateBuffer", error)?;
        Ok(Buffer {
            object,
            bytes,
            kind: PhantomData,
        })
    }

    /// 그래픽카드와 빠르게 주고받을 수 있게 고정한 호스트 메모리.
    pub(crate) fn staging<T: Plain>(&self, len: usize) -> Result<Staging<T>, ClError> {
        let buffer = self.buffer::<T>(len, MEM_ALLOC_HOST_PTR)?;
        let mut error = 0;
        // SAFETY: 버퍼 전체를 되돌려 줄 때까지 연결해 둔다.
        let mapped = unsafe {
            clEnqueueMapBuffer(
                self.queue,
                buffer.object,
                1,
                MAP_READ_WRITE,
                0,
                buffer.bytes(),
                0,
                null(),
                null_mut(),
                &mut error,
            )
        };
        check("clEnqueueMapBuffer", error)?;
        // SAFETY: 연결된 메모리는 `len`칸 이상이고 이 값만 쓴다.
        unsafe { mapped.write_bytes(0, buffer.bytes()) };
        Ok(Staging {
            buffer,
            queue: self.queue,
            data: mapped.cast(),
            len,
        })
    }

    /// `data`를 버퍼의 `offset`번째 칸부터 쓴다. `data`를 다 읽을 때까지 기다린다.
    pub(crate) fn write<T: Plain>(
        &self,
        buffer: &Buffer<T>,
        offset: usize,
        data: &[T],
    ) -> Result<(), ClError> {
        if data.is_empty() {
            return Ok(());
        }
        assert!((offset + data.len()) * size_of::<T>() <= buffer.bytes);
        // SAFETY: 범위는 바로 위에서 확인했고, 끝날 때까지 기다린다.
        check("clEnqueueWriteBuffer", unsafe {
            clEnqueueWriteBuffer(
                self.queue,
                buffer.object,
                1,
                offset * size_of::<T>(),
                size_of_val(data),
                data.as_ptr().cast(),
                0,
                null(),
                null_mut(),
            )
        })
    }

    /// 버퍼의 `offset`번째 칸부터 `out`을 채운다. 앞서 넣은 명령이 모두 끝난 뒤의 값이다.
    pub(crate) fn read<T: Plain>(
        &self,
        buffer: &Buffer<T>,
        offset: usize,
        out: &mut [T],
    ) -> Result<(), ClError> {
        if out.is_empty() {
            return Ok(());
        }
        assert!((offset + out.len()) * size_of::<T>() <= buffer.bytes);
        // SAFETY: 범위는 바로 위에서 확인했고, 끝날 때까지 기다린다.
        check("clEnqueueReadBuffer", unsafe {
            clEnqueueReadBuffer(
                self.queue,
                buffer.object,
                1,
                offset * size_of::<T>(),
                size_of_val(out),
                out.as_mut_ptr().cast(),
                0,
                null(),
                null_mut(),
            )
        })
    }

    /// `global`개의 작업을 `local`개씩 묶어 실행하도록 넣는다. 끝나기를 기다리지 않는다.
    pub(crate) fn run(
        &self,
        kernel: &Kernel,
        global: [usize; 3],
        local: Option<[usize; 3]>,
    ) -> Result<Ticket, ClError> {
        let mut event = null_mut();
        // SAFETY: 차원 수와 배열의 길이가 같다.
        check("clEnqueueNDRangeKernel", unsafe {
            clEnqueueNDRangeKernel(
                self.queue,
                kernel.object,
                3,
                null(),
                global.as_ptr(),
                local.as_ref().map_or(null(), |local| local.as_ptr()),
                0,
                null(),
                &mut event,
            )
        })?;
        Ok(Ticket(event))
    }

    /// 넣은 명령을 바로 시작하게 한다.
    pub(crate) fn flush(&self) -> Result<(), ClError> {
        // SAFETY: 대기열은 살아 있다.
        check("clFlush", unsafe { clFlush(self.queue) })
    }

    pub(crate) fn finish(&self) -> Result<(), ClError> {
        // SAFETY: 대기열은 살아 있다.
        check("clFinish", unsafe { clFinish(self.queue) })
    }

    /// 소스를 이 그래픽카드의 코드로 번역한다.
    pub(crate) fn build(&self, source: &str, options: &str) -> Result<Program, ClError> {
        let text = source.as_ptr().cast::<c_char>();
        let len = source.len();
        let mut error = 0;
        // SAFETY: 문자열은 길이와 함께 넘기고 호출 중에만 읽힌다.
        let object = unsafe { clCreateProgramWithSource(self.context, 1, &text, &len, &mut error) };
        check("clCreateProgramWithSource", error)?;
        let program = Program { object };
        let options = CString::new(options).expect("옵션에 0이 없다");
        // SAFETY: 끝날 때까지 기다리는 방식으로 부른다.
        let code =
            unsafe { clBuildProgram(object, 1, &self.id, options.as_ptr(), null(), null_mut()) };
        if code != 0 {
            return Err(ClError {
                call: "clBuildProgram",
                code,
                detail: self.build_log(&program),
            });
        }
        Ok(program)
    }

    pub(crate) fn build_log(&self, program: &Program) -> String {
        let mut len = 0;
        // SAFETY: 길이를 먼저 묻고 그만큼 받는다.
        unsafe {
            let (object, id) = (program.object, self.id);
            clGetProgramBuildInfo(object, id, PROGRAM_BUILD_LOG, 0, null_mut(), &mut len);
            let mut log = vec![0u8; len];
            let out = log.as_mut_ptr().cast();
            clGetProgramBuildInfo(object, id, PROGRAM_BUILD_LOG, len, out, null_mut());
            String::from_utf8_lossy(&log)
                .trim_end_matches('\0')
                .to_string()
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: 이 값이 마지막으로 쥐고 있던 것들이다.
        unsafe {
            clFinish(self.queue);
            clReleaseCommandQueue(self.queue);
            clReleaseContext(self.context);
        }
    }
}

fn text(device: Object, name: u32) -> Result<String, ClError> {
    let mut len = 0;
    // SAFETY: 길이를 먼저 묻는다.
    check("clGetDeviceInfo", unsafe {
        clGetDeviceInfo(device, name, 0, null_mut(), &mut len)
    })?;
    let mut value = vec![0u8; len];
    // SAFETY: 물어본 길이만큼 받는다.
    check("clGetDeviceInfo", unsafe {
        clGetDeviceInfo(device, name, len, value.as_mut_ptr().cast(), null_mut())
    })?;
    let value = String::from_utf8_lossy(&value);
    Ok(value.trim_end_matches('\0').to_string())
}

/// 4바이트나 8바이트인 값.
fn number(device: Object, name: u32) -> Result<u64, ClError> {
    // 4바이트만 채워도 작은 쪽부터 담는 기계라 값이 같다.
    let mut value = 0u64;
    // SAFETY: 여기서 묻는 값은 모두 8바이트 이하다.
    check("clGetDeviceInfo", unsafe {
        clGetDeviceInfo(device, name, 8, (&raw mut value).cast(), null_mut())
    })?;
    Ok(value)
}

/// 그대로 복사해 넘길 수 있는 값.
///
/// # Safety
///
/// 빈틈이 없고 어떤 비트든 올바른 값이어야 한다.
pub(crate) unsafe trait Plain: Copy {}

unsafe impl Plain for f32 {}
unsafe impl Plain for u16 {}
unsafe impl Plain for u32 {}
unsafe impl Plain for [u32; 2] {}
unsafe impl Plain for [u32; 4] {}

/// 그래픽카드 메모리의 배열.
pub(crate) struct Buffer<T> {
    object: Object,
    bytes: usize,
    kind: PhantomData<T>,
}

// SAFETY: 핸들일 뿐이고 내용은 `Device`를 거쳐서만 읽고 쓴다.
unsafe impl<T> Send for Buffer<T> {}
unsafe impl<T> Sync for Buffer<T> {}

impl<T> Buffer<T> {
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }
}

impl<T> Drop for Buffer<T> {
    fn drop(&mut self) {
        // SAFETY: 만들 때 받은 핸들이고 한 번만 놓는다.
        unsafe { clReleaseMemObject(self.object) };
    }
}

/// [`Device::staging`]으로 얻은 호스트 메모리.
pub(crate) struct Staging<T: Plain> {
    buffer: Buffer<T>,
    queue: Object,
    data: *mut T,
    len: usize,
}

// SAFETY: 이 값만 가리키는 메모리다.
unsafe impl<T: Plain> Send for Staging<T> {}
unsafe impl<T: Plain> Sync for Staging<T> {}

impl<T: Plain> std::ops::Deref for Staging<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        // SAFETY: `len`칸이 연결돼 있고 만들 때 0으로 채웠다.
        unsafe { std::slice::from_raw_parts(self.data, self.len) }
    }
}

impl<T: Plain> std::ops::DerefMut for Staging<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        // SAFETY: 위와 같고, `&mut self`라 혼자 쓴다.
        unsafe { std::slice::from_raw_parts_mut(self.data, self.len) }
    }
}

impl<T: Plain> Drop for Staging<T> {
    fn drop(&mut self) {
        // SAFETY: 연결할 때 받은 주소다.
        unsafe {
            clEnqueueUnmapMemObject(
                self.queue,
                self.buffer.object,
                self.data.cast(),
                0,
                null(),
                null_mut(),
            );
            clFinish(self.queue);
        }
    }
}

pub(crate) struct Program {
    object: Object,
}

// SAFETY: 핸들일 뿐이다.
unsafe impl Send for Program {}
unsafe impl Sync for Program {}

impl Program {
    pub(crate) fn kernel(&self, name: &str) -> Result<Kernel, ClError> {
        let name = CString::new(name).expect("이름에 0이 없다");
        let mut error = 0;
        // SAFETY: 번역을 마친 프로그램이다.
        let object = unsafe { clCreateKernel(self.object, name.as_ptr(), &mut error) };
        check("clCreateKernel", error)?;
        Ok(Kernel { object })
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        // SAFETY: 만들 때 받은 핸들이고 한 번만 놓는다.
        unsafe { clReleaseProgram(self.object) };
    }
}

/// 그래픽카드에서 돌리는 함수 하나와 그 인자.
pub(crate) struct Kernel {
    object: Object,
}

// SAFETY: 인자는 `&mut self`로만 바꾸고, 실행은 여러 스레드에서 넣어도 된다.
unsafe impl Send for Kernel {}
unsafe impl Sync for Kernel {}

impl Kernel {
    /// `index`번째 인자로 버퍼를 넘긴다. 버퍼는 커널을 돌리는 동안 살아 있어야 한다.
    pub(crate) fn buffer<T>(&mut self, index: usize, buffer: &Buffer<T>) -> Result<(), ClError> {
        // SAFETY: 버퍼 인자는 핸들의 주소로 넘긴다.
        check("clSetKernelArg", unsafe {
            let value = (&raw const buffer.object).cast();
            clSetKernelArg(self.object, index as u32, size_of::<Object>(), value)
        })
    }

    pub(crate) fn number(&mut self, index: usize, value: f32) -> Result<(), ClError> {
        // SAFETY: `float` 인자다.
        check("clSetKernelArg", unsafe {
            clSetKernelArg(self.object, index as u32, 4, (&raw const value).cast())
        })
    }
}

impl Drop for Kernel {
    fn drop(&mut self) {
        // SAFETY: 만들 때 받은 핸들이고 한 번만 놓는다.
        unsafe { clReleaseKernel(self.object) };
    }
}

/// 넣은 명령 하나.
pub(crate) struct Ticket(Object);

impl Ticket {
    /// 그래픽카드에서 걸린 시간(초). 시간을 재도록 열었고 명령이 끝났을 때만 부른다.
    pub(crate) fn seconds(&self) -> Result<f64, ClError> {
        let mut times = [0u64; 2];
        for (time, name) in times
            .iter_mut()
            .zip([PROFILING_COMMAND_START, PROFILING_COMMAND_END])
        {
            // SAFETY: 두 값 모두 8바이트다.
            check("clGetEventProfilingInfo", unsafe {
                clGetEventProfilingInfo(self.0, name, 8, (&raw mut *time).cast(), null_mut())
            })?;
        }
        Ok((times[1] - times[0]) as f64 / 1e9)
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        // SAFETY: 명령을 넣을 때 받은 핸들이고 한 번만 놓는다.
        unsafe { clReleaseEvent(self.0) };
    }
}
