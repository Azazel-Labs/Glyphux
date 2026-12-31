//! The bytes of a font file, and whether they're still there.

use std::ops::Deref;
use std::sync::{Arc, Weak};

/// A font file's bytes: shared with whoever else holds them, or part of the program (`include_bytes!`), where they're read
/// in place and take no memory of their own.
#[derive(Clone)]
pub enum FontData {
    Shared(Arc<Vec<u8>>),
    Static(&'static [u8]),
}

impl FontData {
    /// The same bytes for HarfRust, which keeps them as long as it has the font.
    pub(crate) fn blob(&self) -> Arc<dyn AsRef<[u8]> + Send + Sync> {
        match self {
            FontData::Shared(bytes) => bytes.clone(),
            FontData::Static(bytes) => Arc::new(*bytes),
        }
    }

    pub(crate) fn downgrade(&self) -> WeakFontData {
        match self {
            FontData::Shared(bytes) => WeakFontData::Shared(Arc::downgrade(bytes)),
            FontData::Static(bytes) => WeakFontData::Static(bytes),
        }
    }
}

impl Deref for FontData {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            FontData::Shared(bytes) => bytes,
            FontData::Static(bytes) => bytes,
        }
    }
}

impl From<Arc<Vec<u8>>> for FontData {
    fn from(bytes: Arc<Vec<u8>>) -> FontData {
        FontData::Shared(bytes)
    }
}

impl From<&'static [u8]> for FontData {
    fn from(bytes: &'static [u8]) -> FontData {
        FontData::Static(bytes)
    }
}

impl std::fmt::Debug for FontData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes", self.len())
    }
}

/// Which bytes a [`FontData`] has, without keeping them.
#[derive(Clone)]
pub(crate) enum WeakFontData {
    /// Held weakly, so that their address stays theirs.
    Shared(Weak<Vec<u8>>),
    Static(&'static [u8]),
}

impl WeakFontData {
    /// Whether the font is still loaded. One in the program always is.
    pub fn is_loaded(&self) -> bool {
        match self {
            WeakFontData::Shared(bytes) => bytes.strong_count() > 0,
            WeakFontData::Static(_) => true,
        }
    }

    /// Whether both are the same bytes, and not only alike.
    pub fn same(&self, other: &WeakFontData) -> bool {
        match (self, other) {
            (WeakFontData::Shared(a), WeakFontData::Shared(b)) => a.ptr_eq(b),
            (WeakFontData::Static(a), WeakFontData::Static(b)) => std::ptr::eq(*a, *b),
            _ => false,
        }
    }
}
