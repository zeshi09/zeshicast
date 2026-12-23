//! Reading D-Bus replies without trusting their shape.
//!
//! `glib::Variant::child_value`, `n_children` and `VariantDict::new` assert on
//! a value of another type, and a peer chooses what it sends: an empty reply
//! must not kill the poller or the UI. For one child, use
//! `Variant::try_child_value`.

use glib::variant::StaticVariantType;
use glib::{Variant, VariantDict, VariantTy};

/// The children of a container; none for anything else.
pub(crate) fn children(value: &Variant) -> impl Iterator<Item = Variant> + '_ {
    let count = if value.is_container() {
        value.n_children()
    } else {
        0
    };
    (0..count).filter_map(|index| value.try_child_value(index))
}

/// The content of a `v`.
pub(crate) fn unboxed(value: &Variant) -> Option<Variant> {
    value
        .is_type(VariantTy::VARIANT)
        .then(|| value.as_variant())
        .flatten()
}

/// The value in a `Properties.Get` reply, `(v,)`.
pub(crate) fn property_from_reply(reply: &Variant) -> Option<Variant> {
    unboxed(&reply.try_child_value(0)?)
}

/// An `a{sv}` as a dictionary.
pub(crate) fn dict(value: &Variant) -> Option<VariantDict> {
    value
        .is_type(&VariantDict::static_variant_type())
        .then(|| VariantDict::new(Some(value)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glib::variant::ToVariant;

    #[test]
    fn a_value_of_the_wrong_shape_reads_as_nothing() {
        for wrong in [().to_variant(), 5u32.to_variant(), "text".to_variant()] {
            assert_eq!(children(&wrong).count(), 0, "{wrong:?}");
            assert_eq!(unboxed(&wrong), None, "{wrong:?}");
            assert_eq!(property_from_reply(&wrong), None, "{wrong:?}");
            assert!(dict(&wrong).is_none(), "{wrong:?}");
        }
        assert_eq!(property_from_reply(&("not boxed",).to_variant()), None);
    }

    #[test]
    fn a_property_reply_is_unboxed() {
        // A `Variant` inside a tuple is boxed: this is `(v,)`.
        let reply = (7u32.to_variant(),).to_variant();
        assert_eq!(property_from_reply(&reply), Some(7u32.to_variant()));
    }
}
