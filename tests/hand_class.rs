//! 핸드 클래스의 순서, 표기, 콤보.

use std::collections::HashSet;

use gto_solver::{Combo, HandClass};

fn class(text: &str) -> HandClass {
    text.parse().unwrap()
}

#[test]
fn classes_are_ordered_as_the_range_matrix_read_row_by_row() {
    let names: Vec<String> = HandClass::all().map(|c| c.to_string()).collect();
    assert_eq!(names.len(), 169);
    assert_eq!(names[..3], ["AA", "AKs", "AQs"]);
    assert_eq!(names[12..16], ["A2s", "AKo", "KK", "KQs"]);
    assert_eq!(names[168], "22");
    for (index, class) in HandClass::all().enumerate() {
        assert_eq!(class.index(), index);
        assert_eq!(HandClass::from_index(index), Some(class));
        assert_eq!(class.to_string().parse(), Ok(class));
    }
    assert_eq!(HandClass::from_index(169), None);
}

#[test]
fn combos_are_split_into_classes_without_overlap() {
    let mut seen = HashSet::new();
    let mut shapes = [0; 3];
    for class in HandClass::all() {
        let combos: Vec<Combo> = class.combos().collect();
        assert_eq!(combos.len(), class.combo_count(), "{class}");
        shapes[match class.combo_count() {
            6 => 0,
            4 => 1,
            _ => 2,
        }] += 1;
        for combo in combos {
            assert_eq!(HandClass::from(combo), class, "{combo}");
            assert!(seen.insert(combo), "{combo}");
        }
    }
    assert_eq!(seen.len(), Combo::COUNT);
    assert_eq!(shapes, [13, 78, 78]);
}

#[test]
fn only_notation_for_exactly_one_class_is_read() {
    assert_eq!(class("KAs"), class("AKs"));
    for text in ["", "A", "AK", "AAs", "AAo", "AKx", "AKs ", "AsKh", "QQ+"] {
        assert!(text.parse::<HandClass>().is_err(), "{text:?}");
    }
}
