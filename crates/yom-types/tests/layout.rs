//! Integration tests for Phase 2 target data layout (P2.01).

use yom_types::{Layout, LayoutError, align_up, array_layout, describe_struct, struct_layout};

#[test]
fn align_up_rounds_powers_of_two_and_rejects_invalid_alignments() {
    assert_eq!(align_up(0, 1), Ok(0));
    assert_eq!(align_up(7, 8), Ok(8));
    assert_eq!(align_up(8, 8), Ok(8));
    assert_eq!(align_up(9, 4), Ok(12));
    assert_eq!(align_up(1, 3), Err(LayoutError::InvalidAlignment(3)));
    assert_eq!(align_up(1, 0), Err(LayoutError::InvalidAlignment(0)));
    assert_eq!(align_up(usize::MAX, 2), Err(LayoutError::Overflow));
}

#[test]
fn struct_layout_matches_system_v_offsets_and_size() {
    let fields = [
        Layout { size: 1, align: 1 },
        Layout { size: 8, align: 8 },
        Layout { size: 2, align: 2 },
        Layout { size: 4, align: 4 },
    ];
    let (layout, offsets) = struct_layout(&fields).expect("layout");
    assert_eq!(offsets, vec![0, 8, 16, 20]);
    assert_eq!(layout, Layout { size: 24, align: 8 });

    let (described_layout, described) = describe_struct(&fields).expect("described");
    assert_eq!(described_layout, layout);
    assert_eq!(described.len(), 4);
    assert_eq!(described[1].offset, 8);
    assert_eq!(described[1].size, 8);
    assert_eq!(described[3].align, 4);
}

#[test]
fn nested_struct_and_array_layouts_compose() {
    let inner = struct_layout(&[Layout { size: 1, align: 1 }, Layout { size: 4, align: 4 }])
        .expect("inner")
        .0;
    assert_eq!(inner, Layout { size: 8, align: 4 });

    let (outer, offsets) = struct_layout(&[
        Layout { size: 1, align: 1 },
        inner,
        array_layout(Layout { size: 2, align: 2 }, 3).expect("array"),
    ])
    .expect("outer");
    assert_eq!(offsets, vec![0, 4, 12]);
    assert_eq!(outer, Layout { size: 20, align: 4 });

    assert_eq!(
        array_layout(Layout { size: 8, align: 8 }, 4),
        Ok(Layout { size: 32, align: 8 })
    );
    assert_eq!(
        array_layout(Layout { size: 2, align: 2 }, 3),
        Ok(Layout { size: 6, align: 2 })
    );
}

#[test]
fn empty_and_overflowing_layouts_are_handled() {
    assert_eq!(
        struct_layout(&[]),
        Ok((Layout { size: 0, align: 1 }, Vec::new()))
    );
    assert_eq!(
        array_layout(Layout { size: 4, align: 4 }, 0),
        Ok(Layout { size: 0, align: 4 })
    );
    assert_eq!(
        array_layout(Layout { size: 2, align: 2 }, usize::MAX),
        Err(LayoutError::Overflow)
    );
    assert_eq!(
        struct_layout(&[
            Layout {
                size: usize::MAX,
                align: 1
            },
            Layout { size: 1, align: 1 }
        ]),
        Err(LayoutError::Overflow)
    );
    assert_eq!(
        struct_layout(&[Layout { size: 4, align: 3 }]),
        Err(LayoutError::InvalidAlignment(3))
    );
}

#[test]
fn layout_errors_display_useful_messages() {
    assert!(
        LayoutError::InvalidAlignment(3)
            .to_string()
            .contains("alignment")
    );
    assert!(LayoutError::Overflow.to_string().contains("overflow"));
}
