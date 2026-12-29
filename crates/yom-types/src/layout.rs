//! Target data layout calculations for aggregates (Phase 2 P2.01).
//!
//! Layouts are for the Linux x86-64 System V target used by Phase 1/2: field
//! offsets are aligned up to each field's alignment, struct alignment is the
//! maximum field alignment, and size is rounded up to struct alignment. All
//! arithmetic is checked so oversized layouts are reported instead of wrapping.

use crate::primitive::{ArrayElement, Layout, Primitive, Type};

/// Physical storage slot of an owned heap handle on the Linux x86-64 target.
///
/// Strings, buffers, structs and arrays are represented in payload storage as
/// `i64` pointers, even when their logical aggregate layout is smaller.
pub const HANDLE_LAYOUT: Layout = Layout { size: 8, align: 8 };

/// Why a layout calculation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// Alignment is zero or not a power of two.
    InvalidAlignment(usize),
    /// Size, offset, or element-count arithmetic overflowed `usize`.
    Overflow,
    /// The type has no physical storage layout (`void` or the recovery type).
    UnsupportedType(Type),
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidAlignment(align) => {
                write!(formatter, "alignment {align} is not a nonzero power of two")
            }
            Self::Overflow => formatter.write_str("layout arithmetic overflows the target size"),
            Self::UnsupportedType(ty) => {
                write!(formatter, "type `{ty}` has no physical storage layout")
            }
        }
    }
}

impl std::error::Error for LayoutError {}

/// Returns the smallest multiple of `align` greater than or equal to `offset`.
pub fn align_up(offset: usize, align: usize) -> Result<usize, LayoutError> {
    if align == 0 || !align.is_power_of_two() {
        return Err(LayoutError::InvalidAlignment(align));
    }
    let mask = align - 1;
    offset
        .checked_add(mask)
        .map(|value| value & !mask)
        .ok_or(LayoutError::Overflow)
}

/// Layout of one field within an aggregate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldLayout {
    /// Byte offset from the start of the aggregate.
    pub offset: usize,
    /// Field size in bytes.
    pub size: usize,
    /// Field alignment.
    pub align: usize,
}

/// Computes the aggregate layout and per-field offsets for `fields`.
///
/// Returns the total [`Layout`] and a vector of field offsets in input order.
pub fn struct_layout(fields: &[Layout]) -> Result<(Layout, Vec<usize>), LayoutError> {
    let mut offset = 0usize;
    let mut aggregate_align = 1usize;
    let mut offsets = Vec::with_capacity(fields.len());
    for field in fields {
        if field.align == 0 || !field.align.is_power_of_two() {
            return Err(LayoutError::InvalidAlignment(field.align));
        }
        let aligned = align_up(offset, field.align)?;
        offsets.push(aligned);
        offset = aligned
            .checked_add(field.size)
            .ok_or(LayoutError::Overflow)?;
        aggregate_align = aggregate_align.max(field.align);
    }
    let size = align_up(offset, aggregate_align)?;
    Ok((
        Layout {
            size,
            align: aggregate_align,
        },
        offsets,
    ))
}

/// Computes the layout of a fixed-size array with `length` elements.
pub fn array_layout(element: Layout, length: usize) -> Result<Layout, LayoutError> {
    if element.align == 0 || !element.align.is_power_of_two() {
        return Err(LayoutError::InvalidAlignment(element.align));
    }
    let size = element
        .size
        .checked_mul(length)
        .ok_or(LayoutError::Overflow)?;
    let size = align_up(size, element.align)?;
    Ok(Layout {
        size,
        align: element.align,
    })
}

/// Returns the checked physical storage slot layout for one value of `ty`.
///
/// Primitive scalars keep their target layout; string/buffer handles, the
/// sealed `Arguments`/`ProcessOutput` handles (ADR-029), the sealed
/// `JsonValue` handle (ADR-030) and the sealed `Child` handle
/// (ADR-031), and struct/array values occupy
/// pointer-sized handle slots because MIR locals and payload fields
/// store handles, not inline aggregate payloads.
pub fn slot_layout(ty: Type) -> Result<Layout, LayoutError> {
    match ty {
        Type::Primitive(Primitive::Void) | Type::Error => Err(LayoutError::UnsupportedType(ty)),
        Type::Primitive(Primitive::String | Primitive::Buffer)
        | Type::Struct(_)
        | Type::Enum(_)
        | Type::Arguments
        | Type::ProcessOutput
        | Type::JsonValue
        | Type::Child
        | Type::Array { .. } => Ok(HANDLE_LAYOUT),
        Type::Primitive(primitive) => Ok(primitive.layout()),
    }
}

/// Computes checked physical payload offsets for a struct from its field types.
///
/// Each field occupies the physical slot described by [`slot_layout`], so
/// nested struct/array fields are pointer-sized handle slots.
pub fn struct_slot_layout(fields: &[Type]) -> Result<(Layout, Vec<usize>), LayoutError> {
    let layouts = fields
        .iter()
        .map(|ty| slot_layout(*ty))
        .collect::<Result<Vec<_>, _>>()?;
    struct_layout(&layouts)
}

/// Computes the checked physical payload layout of an array.
///
/// The stride of the array is the element's [`slot_layout`] size: struct
/// elements use 8-byte handle slots and primitive scalars keep their size.
pub fn array_slot_layout(element: ArrayElement, length: usize) -> Result<Layout, LayoutError> {
    array_layout(slot_layout(element.to_type())?, length)
}

/// Returns detailed field layouts (offset, size and alignment) for `fields`.
pub fn describe_struct(fields: &[Layout]) -> Result<(Layout, Vec<FieldLayout>), LayoutError> {
    let (layout, offsets) = struct_layout(fields)?;
    let described = fields
        .iter()
        .zip(offsets)
        .map(|(field, offset)| FieldLayout {
            offset,
            size: field.size,
            align: field.align,
        })
        .collect();
    Ok((layout, described))
}

#[cfg(test)]
mod tests {
    use super::{
        HANDLE_LAYOUT, LayoutError, align_up, array_layout, array_slot_layout, describe_struct,
        slot_layout, struct_layout, struct_slot_layout,
    };
    use crate::primitive::{ArrayElement, Layout, Primitive, Type};
    use yom_resolve::SymbolId;

    #[test]
    fn alignment_and_overflow_are_checked() {
        assert_eq!(align_up(0, 1), Ok(0));
        assert_eq!(align_up(1, 8), Ok(8));
        assert_eq!(align_up(9, 8), Ok(16));
        assert_eq!(align_up(1, 3), Err(LayoutError::InvalidAlignment(3)));
        assert_eq!(align_up(1, 0), Err(LayoutError::InvalidAlignment(0)));
        assert_eq!(align_up(usize::MAX, 2), Err(LayoutError::Overflow));
    }

    #[test]
    fn struct_offsets_match_x86_64_alignment() {
        let fields = [
            Layout { size: 1, align: 1 },
            Layout { size: 8, align: 8 },
            Layout { size: 2, align: 2 },
        ];
        let (layout, offsets) = struct_layout(&fields).expect("layout");
        assert_eq!(offsets, vec![0, 8, 16]);
        assert_eq!(layout, Layout { size: 24, align: 8 });

        let (layout, described) = describe_struct(&fields).expect("described");
        assert_eq!(layout, Layout { size: 24, align: 8 });
        assert_eq!(described[1].offset, 8);
        assert_eq!(described[2].size, 2);
    }

    #[test]
    fn arrays_and_nested_aggregates_layout_without_overflow() {
        let element = Layout { size: 2, align: 2 };
        assert_eq!(array_layout(element, 3), Ok(Layout { size: 6, align: 2 }));
        assert_eq!(
            array_layout(element, usize::MAX),
            Err(LayoutError::Overflow)
        );

        let nested = Layout { size: 24, align: 8 };
        let (layout, offsets) = struct_layout(&[element, nested]).expect("nested");
        assert_eq!(offsets, vec![0, 8]);
        assert_eq!(layout, Layout { size: 32, align: 8 });
    }

    #[test]
    fn empty_struct_is_zero_sized_with_unit_alignment() {
        let (layout, offsets) = struct_layout(&[]).expect("empty");
        assert_eq!(layout, Layout { size: 0, align: 1 });
        assert!(offsets.is_empty());
    }

    #[test]
    fn invalid_field_alignment_and_offset_overflow_are_rejected() {
        assert_eq!(
            struct_layout(&[Layout { size: 4, align: 3 }]),
            Err(LayoutError::InvalidAlignment(3))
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
    }

    #[test]
    fn physical_slots_use_handle_storage_for_aggregates() {
        let tiny = Type::Struct(SymbolId::from_index(0));
        assert_eq!(slot_layout(tiny), Ok(HANDLE_LAYOUT));
        assert_eq!(
            slot_layout(Type::Array {
                element: ArrayElement::Primitive(Primitive::U8),
                length: 3,
            }),
            Ok(HANDLE_LAYOUT)
        );
        assert_eq!(
            slot_layout(Type::primitive(Primitive::U8)),
            Ok(Layout { size: 1, align: 1 })
        );
        assert_eq!(
            slot_layout(Type::primitive(Primitive::String)),
            Ok(HANDLE_LAYOUT)
        );
        assert_eq!(slot_layout(Type::Arguments), Ok(HANDLE_LAYOUT));
        assert_eq!(slot_layout(Type::ProcessOutput), Ok(HANDLE_LAYOUT));
        assert_eq!(slot_layout(Type::JsonValue), Ok(HANDLE_LAYOUT));
        assert_eq!(slot_layout(Type::Child), Ok(HANDLE_LAYOUT));
        assert_eq!(
            slot_layout(Type::void()),
            Err(LayoutError::UnsupportedType(Type::void()))
        );
        assert_eq!(
            slot_layout(Type::Error),
            Err(LayoutError::UnsupportedType(Type::Error))
        );

        let (mixed, offsets) = struct_slot_layout(&[
            Type::primitive(Primitive::U8),
            tiny,
            Type::primitive(Primitive::U8),
        ])
        .expect("mixed layout");
        assert_eq!(offsets, vec![0, 8, 16]);
        assert_eq!(mixed, Layout { size: 24, align: 8 });

        let (empty_array_field, offsets) = struct_slot_layout(&[Type::Array {
            element: ArrayElement::Primitive(Primitive::U8),
            length: 0,
        }])
        .expect("empty array field");
        assert_eq!(offsets, vec![0]);
        assert_eq!(empty_array_field, Layout { size: 8, align: 8 });

        assert_eq!(
            array_slot_layout(ArrayElement::Struct(SymbolId::from_index(0)), 3),
            Ok(Layout { size: 24, align: 8 })
        );
        assert_eq!(
            array_slot_layout(ArrayElement::Primitive(Primitive::U8), 3),
            Ok(Layout { size: 3, align: 1 })
        );
        assert_eq!(
            array_slot_layout(ArrayElement::Primitive(Primitive::Int), usize::MAX),
            Err(LayoutError::Overflow)
        );
    }
}
