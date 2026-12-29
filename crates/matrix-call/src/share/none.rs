//! Phones receive a shared screen and do not send theirs.

use super::Grab;

pub(super) fn available() -> bool {
    false
}

pub(crate) fn open() -> Option<Box<dyn Grab>> {
    None
}
