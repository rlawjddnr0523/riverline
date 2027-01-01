"""셋이 보는 플랍을 푼 결과로 보정값을 맞춘다.
쓰는 법: python3 tools/three_way_fit.py <세 명의 승률표 파일> <상황 파일> <three_way_flop solve의 출력>
상황 파일은 examples/three_way_spots.rs가 만든다."""
import json,sys
import numpy as np
N=169; P=N*(N+1)//2
T=np.fromfile(sys.argv[1],dtype='<u8').reshape(N,P).astype(float)
idx=np.zeros((N,N),int)
for b in range(N):
    for c in range(b,N): idx[b,c]=idx[c,b]=b*(2*N-b+1)//2+c-b
F=T[:,idx]                      # F[a,b,c]: a의 몫
spots={s["path"]:s for s in json.load(open(sys.argv[2]))}
runs={}
for l in open(sys.argv[3]):
    if l.startswith("{"):
        r=json.loads(l); runs.setdefault(r["path"],[]).append(r)
S0=F; S1=np.transpose(F,(1,0,2)); S2=np.transpose(F,(1,2,0))   # [a,b,c]에서 b의 몫 = F[b,a,c], c의 몫 = F[c,a,b]
tot=S0+S1+S2
def model(R,w):
    d=sum(x*y for x,y in zip(w,(S0,S1,S2))); d[d==0]=1
    # 콤보 수는 tot에 이미 들어 있으므로 레인지는 클래스 빈도 그대로 곱한다
    W=np.einsum('abc,a,b,c->abc',tot,*R); Z=W.sum()
    shares=[W*(wi*s/d) for wi,s in zip(w,(S0,S1,S2))]
    return [x.sum()/Z for x in shares],shares,W,Z
for path,rs in runs.items():
    s=spots[path]; R=[np.array(g) for g in s["ranges"]]; pot=s["pot"]
    w=np.array([r["flop_weight"] for r in rs]); w/=w.sum()
    eq=np.array([[sum(x) for x in r["equity"]] for r in rs]); va=np.array([[sum(x) for x in r["value"]] for r in rs])/pot
    best=np.array([r["best"] for r in rs])/pot
    E,_,_,_=model(R,(1,1,1)); d=((va-eq)*w[:,None]).sum(0); got=np.array(E)+d
    err=np.sqrt(((va-eq-d)**2).mean(0)/max(1,len(rs)-1))
    print(f'\n{path}\n  자리 {s["seats"]} 팟 {pot} 남은 칩 {s["stack"]} 이르는 비율 {100*s["reach"]:.2f}% 플랍 {len(rs)}개, 덜 풀린 정도(더 버는 양 최대) {100*(best-va).max():.2f}%')
    print("  승률   ",(100*np.array(E)).round(2)); print("  얻은 팟",(100*got).round(2),"±",(100*err).round(2),"합",round(100*got.sum(),2))
    g=got/got.sum()
    k=[1.0,1.0]
    for _ in range(60):      # 앞 두 자리의 보정값을 번갈아 맞춘다
        m,_,_,_=model(R,(k[0],k[1],1.0)); 
        for i in (0,1): k[i]*=(g[i]/m[i])*(m[2]/g[2])
        if max(abs(m[i]-g[i]) for i in range(3))<1e-6: break
    print("  자리마다 맞춘 보정값",[round(x,2) for x in k],"(마지막 자리 1)")
    for f in (.85,.7,.6): print(f"  보정값 {f}이면",(100*np.array(model(R,(f,f,1))[0])).round(2))
