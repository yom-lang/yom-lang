use std::fs;
use std::path::Path;

use crate::{SourceError, SourceFile, SourceId};

/// Owns loaded source files and assigns their [`SourceId`]s.
///
/// Identifiers are sequential from zero in insertion order and are never
/// reused or reordered. Adding a file with the same display name twice creates
/// two distinct entries; deduplication is the caller's responsibility.
#[derive(Debug, Default, Clone)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    /// Creates an empty source map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds already-decoded UTF-8 text under a display name and returns its ID.
    pub fn add_file(&mut self, name: impl Into<String>, text: impl Into<String>) -> SourceId {
        let id = SourceId::from_index(self.files.len());
        self.files.push(SourceFile::new(id, name, text));
        id
    }

    /// Reads `path` from disk, validates UTF-8, adds it and returns its ID.
    ///
    /// The file's display name is `path` as given. On error nothing is added
    /// to the map, so the next successful file receives the next unused ID.
    pub fn load_file(&mut self, path: impl AsRef<Path>) -> Result<SourceId, SourceError> {
        let path = path.as_ref();
        let bytes = fs::read(path).map_err(|error| SourceError::Io {
            path: path.to_path_buf(),
            kind: error.kind(),
            message: error.to_string(),
        })?;
        let text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => {
                let utf8 = error.utf8_error();
                return Err(SourceError::InvalidUtf8 {
                    path: path.to_path_buf(),
                    valid_up_to: utf8.valid_up_to(),
                    error_len: utf8.error_len(),
                });
            }
        };
        let name = path.display().to_string();
        Ok(self.add_file(name, text))
    }

    /// Returns the file at `id`'s index, if that index is in range.
    ///
    /// `id` must have been allocated by this map. Identifiers are not tagged
    /// with map identity, so an ID from another map whose index is in range
    /// resolves to this map's file at that index. Never mix IDs across maps;
    /// [`SourceId`] documents this map-local contract.
    pub fn file(&self, id: SourceId) -> Option<&SourceFile> {
        self.files.get(id.index()).filter(|file| file.id() == id)
    }

    /// Returns all files in identifier order.
    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }

    /// Returns the number of files in the map.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Returns whether the map contains no files.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::SourceMap;
    use crate::SourceId;

    #[test]
    fn assigns_sequential_identifiers() {
        let mut map = SourceMap::new();
        assert!(map.is_empty());
        let first = map.add_file("a.yom", "one");
        let second = map.add_file("b.yom", "two");
        assert_eq!(first, SourceId::from_index(0));
        assert_eq!(second, SourceId::from_index(1));
        assert_eq!(map.len(), 2);
        assert!(!map.is_empty());
        assert_eq!(map.file(first).map(|file| file.name()), Some("a.yom"));
        assert_eq!(map.file(second).map(|file| file.text()), Some("two"));
        assert_eq!(map.files().len(), 2);
        assert_eq!(map.files()[0].id(), first);
        assert_eq!(map.files()[1].id(), second);
    }

    #[test]
    fn returns_none_for_unknown_identifiers() {
        let mut map = SourceMap::new();
        let first = map.add_file("a.yom", "one");
        assert!(map.file(first).is_some());
        assert!(map.file(SourceId::from_index(1)).is_none());
        assert!(SourceMap::new().file(SourceId::from_index(0)).is_none());
    }

    #[test]
    fn duplicate_display_names_get_distinct_identifiers() {
        let mut map = SourceMap::new();
        let first = map.add_file("main.yom", "first");
        let second = map.add_file("main.yom", "second");
        assert_ne!(first, second);
        assert_eq!(map.file(first).map(|file| file.text()), Some("first"));
        assert_eq!(map.file(second).map(|file| file.text()), Some("second"));
    }
}
