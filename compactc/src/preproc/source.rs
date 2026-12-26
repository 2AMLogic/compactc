//! Source files, byte spans, and line and column lookup.

use std::sync::Arc;

/// One inclusion of a file in a [`SourceMap`].
///
/// Including one file twice gives two different `FileId`s. Each copy has its
/// own bytes and its own include chain, so a position never has to say which
/// visit it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(usize);

/// A byte offset into the virtual concatenation of every file a [`SourceMap`]
/// holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BytePos(pub usize);

/// A half-open range of bytes `[lo, hi)` in the virtual concatenation of a
/// [`SourceMap`].
///
/// A span never crosses from one file into another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    /// The first byte of the range.
    pub lo: BytePos,
    /// One past the last byte of the range.
    pub hi: BytePos,
}

impl Span {
    /// A range of bytes.
    pub fn new(lo: BytePos, hi: BytePos) -> Self {
        Self { lo, hi }
    }

    /// Whether the range holds no byte.
    pub fn is_empty(self) -> bool {
        self.lo == self.hi
    }
}

/// A byte position resolved against a [`SourceMap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loc {
    /// The file the position is in.
    pub file: FileId,
    /// The one-based line the position is on.
    pub line: usize,
    /// The one-based column of the position, counted in characters.
    pub column: usize,
}

/// One inclusion of one file.
#[derive(Debug)]
pub struct SourceFile {
    id: FileId,
    name: String,
    text: Arc<str>,
    /// The file's range in the virtual concatenation.
    span: Span,
    /// The byte offset of each line's first character, counted from the start
    /// of the file.
    line_starts: Vec<usize>,
    /// The `include` directive the file was included by, or `None` for a root
    /// file.
    included_from: Option<Span>,
}

impl SourceFile {
    /// The file's identifier.
    pub fn id(&self) -> FileId {
        self.id
    }

    /// The name diagnostics report the file under: the path it was opened by.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The file's text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// A shared handle on the file's text.
    pub(crate) fn share(&self) -> Arc<str> {
        Arc::clone(&self.text)
    }

    /// The file's range in the virtual concatenation.
    pub fn span(&self) -> Span {
        self.span
    }

    /// The `include` directive the file was included by, or `None` for a root
    /// file.
    pub fn included_from(&self) -> Option<Span> {
        self.included_from
    }

    /// How many lines the file has. A file that ends in a line break has one
    /// more, empty, line after it.
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// Resolves a byte position that lies in the file.
    pub fn locate(&self, pos: BytePos) -> Option<Loc> {
        let offset = pos.0.checked_sub(self.span.lo.0)?;
        let line = self
            .line_starts
            .partition_point(|start| *start <= offset)
            .checked_sub(1)?;
        let before = self.text.get(self.line_starts[line]..offset)?;
        Some(Loc {
            file: self.id,
            line: line + 1,
            column: before.chars().count() + 1,
        })
    }
}

/// The text of every file a pass reads, each at its own offset in one
/// virtual concatenation.
///
/// Each file starts one byte after its predecessor ends, so a position at the
/// end of one file is never mistaken for the start of the next.
#[derive(Debug, Default)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    /// A map that holds no file.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `text` as a new inclusion of a file named `name`, which the
    /// directive `included_from` asked for, or which is a root file when that
    /// is `None`.
    pub fn add_file(
        &mut self,
        name: impl Into<String>,
        text: impl Into<Arc<str>>,
        included_from: Option<Span>,
    ) -> FileId {
        let text: Arc<str> = text.into();
        let start = self.files.last().map_or(0, |file| file.span.hi.0 + 1);
        let line_starts = std::iter::once(0)
            .chain(
                text.bytes()
                    .enumerate()
                    .filter(|(_, byte)| *byte == b'\n')
                    .map(|(index, _)| index + 1),
            )
            .collect();
        let id = FileId(self.files.len());
        self.files.push(SourceFile {
            id,
            name: name.into(),
            span: Span::new(BytePos(start), BytePos(start + text.len())),
            text,
            line_starts,
            included_from,
        });
        id
    }

    /// Every file, in the order they were added.
    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }

    /// The file `id` names.
    pub fn file(&self, id: FileId) -> &SourceFile {
        &self.files[id.0]
    }

    /// Resolves a byte position that lies in a file.
    pub fn lookup(&self, pos: BytePos) -> Option<Loc> {
        let index = self
            .files
            .partition_point(|file| file.span.lo <= pos)
            .checked_sub(1)?;
        self.files[index].locate(pos)
    }

    /// Lift two spelling or call sites to their nearest common including
    /// file. Included files always have a higher index than their parent.
    pub(crate) fn cover(&self, mut first: Span, mut last: Span) -> Span {
        let file_of = |pos| self.files.partition_point(|file| file.span.lo <= pos) - 1;
        loop {
            let (a, b) = (file_of(first.lo), file_of(last.lo));
            if a == b {
                return Span::new(first.lo, last.hi);
            }
            let (span, file) = if a > b {
                (&mut first, a)
            } else {
                (&mut last, b)
            };
            *span = self.files[file]
                .included_from
                .expect("nested syntax has an includer");
        }
    }

    /// The text a span covers, or `None` when it leaves its file.
    pub fn snippet(&self, span: Span) -> Option<&str> {
        let file = self.files.get(
            self.files
                .partition_point(|file| file.span.lo <= span.lo)
                .checked_sub(1)?,
        )?;
        let lo = span.lo.0.checked_sub(file.span.lo.0)?;
        let hi = span.hi.0.checked_sub(file.span.lo.0)?;
        file.text.get(lo..hi)
    }

    /// Where the `include` directives that led to `file` are, nearest first.
    pub fn includers(&self, file: FileId) -> impl Iterator<Item = Loc> + '_ {
        let mut next = self.file(file).included_from();
        std::iter::from_fn(move || {
            let loc = self.lookup(next.take()?.lo)?;
            next = self.file(loc.file).included_from();
            Some(loc)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOP: &str = "module top;\n  `include \"leaf.va\"\nendmodule\n";
    const LEAF: &str = "// leaf\n";

    fn map_with_two_files() -> (SourceMap, FileId, FileId) {
        let mut map = SourceMap::new();
        let top = map.add_file("top.va", TOP, None);
        let leaf = map.add_file("leaf.va", LEAF, Some(top_span(&map, top)));
        (map, top, leaf)
    }

    fn top_span(map: &SourceMap, top: FileId) -> Span {
        let text = map.file(top).text();
        let start = text.find("`include").expect("directive");
        Span::new(
            BytePos(map.file(top).span().lo.0 + start),
            BytePos(map.file(top).span().lo.0 + start + 18),
        )
    }

    #[test]
    fn positions_resolve_to_one_based_lines_and_columns() {
        let (map, top, _) = map_with_two_files();
        let base = map.file(top).span().lo.0;
        let at = |offset: usize| map.lookup(BytePos(base + offset));
        assert_eq!(
            at(0),
            Some(Loc {
                file: top,
                line: 1,
                column: 1
            })
        );
        assert_eq!(at(11).map(|loc| (loc.line, loc.column)), Some((1, 12)));
        assert_eq!(at(12).map(|loc| (loc.line, loc.column)), Some((2, 1)));
        assert_eq!(at(13).map(|loc| (loc.line, loc.column)), Some((2, 2)));
        assert_eq!(at(14).map(|loc| (loc.line, loc.column)), Some((2, 3)));
        assert_eq!(
            at(TOP.len()).map(|loc| (loc.line, loc.column)),
            Some((4, 1))
        );
    }

    #[test]
    fn the_end_of_a_file_is_not_the_start_of_the_next() {
        let (map, top, leaf) = map_with_two_files();
        let end = map.file(top).span().hi;
        assert_eq!(map.lookup(end).map(|loc| loc.file), Some(top));
        assert_eq!(
            map.lookup(BytePos(end.0 + 1)).map(|loc| loc.file),
            Some(leaf)
        );
        assert_eq!(
            map.lookup(BytePos(end.0 + 2)).map(|loc| loc.file),
            Some(leaf)
        );
        assert_eq!(
            map.lookup(map.file(leaf).span().hi).map(|loc| loc.file),
            Some(leaf)
        );
        assert_eq!(map.lookup(BytePos(map.file(leaf).span().hi.0 + 1)), None);
    }

    #[test]
    fn a_position_before_the_first_file_or_inside_a_character_is_not_resolved() {
        let mut map = SourceMap::new();
        assert_eq!(map.lookup(BytePos(0)), None);
        let file = map.add_file("u.vams", "é\n", None);
        assert_eq!(
            map.lookup(BytePos(0)),
            Some(Loc {
                file,
                line: 1,
                column: 1
            })
        );
        assert_eq!(map.lookup(BytePos(1)), None);
        assert_eq!(
            map.lookup(BytePos(3)),
            Some(Loc {
                file,
                line: 2,
                column: 1
            })
        );
    }

    #[test]
    fn columns_count_characters_and_lines_count_every_style_of_line_break() {
        let mut map = SourceMap::new();
        let file = map.add_file("crlf.va", "a\r\nb\r\n", None);
        let base = map.file(file).span().lo.0;
        assert_eq!(map.file(file).line_count(), 3);
        let at = |offset: usize| map.lookup(BytePos(base + offset));
        assert_eq!(at(2).map(|loc| (loc.line, loc.column)), Some((1, 3)));
        assert_eq!(at(3).map(|loc| (loc.line, loc.column)), Some((2, 1)));
        assert_eq!(at(6).map(|loc| (loc.line, loc.column)), Some((3, 1)));
        let empty = map.add_file("empty.va", "", None);
        assert_eq!(map.file(empty).line_count(), 1);
    }

    #[test]
    fn snippets_stay_inside_one_file() {
        let (map, top, leaf) = map_with_two_files();
        let (top_span, leaf_span) = (map.file(top).span(), map.file(leaf).span());
        assert_eq!(map.snippet(top_span), Some(TOP));
        assert_eq!(map.snippet(leaf_span), Some(LEAF));
        assert_eq!(
            map.snippet(Span::new(top_span.lo, BytePos(top_span.hi.0 + 1))),
            None
        );
        assert_eq!(map.snippet(Span::new(BytePos(0), BytePos(0))), Some(""));
        assert_eq!(map.snippet(Span::new(BytePos(1), BytePos(3))), Some("od"));
    }

    #[test]
    fn including_one_file_twice_gives_two_files_with_different_chains() {
        let mut map = SourceMap::new();
        let top = map.add_file("top.va", TOP, None);
        let directive = top_span(&map, top);
        let first = map.add_file("leaf.va", LEAF, Some(directive));
        let second = map.add_file("leaf.va", LEAF, Some(directive));
        assert_ne!(first, second);
        assert_eq!(map.file(first).text(), map.file(second).text());
        let chain: Vec<Loc> = map.includers(second).collect();
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].file, top);
        assert_eq!(map.includers(top).count(), 0);
    }

    #[test]
    fn repeated_inclusions_are_added_in_increasing_order() {
        let (map, top, leaf) = map_with_two_files();
        assert_eq!(map.files().len(), 2);
        assert_eq!(map.files()[0].id(), top);
        assert_eq!(map.files()[1].id(), leaf);
        assert_eq!(map.file(leaf).included_from(), Some(top_span(&map, top)));
    }

    #[test]
    fn a_directive_inside_a_character_ends_the_chain_permanently() {
        let mut map = SourceMap::new();
        let top = map.add_file("top.va", "é\n", None);
        let inside = BytePos(map.file(top).span().lo.0 + 1);
        let mid = map.add_file(
            "mid.va",
            TOP,
            Some(Span::new(inside, BytePos(inside.0 + 1))),
        );
        let leaf = map.add_file("leaf.va", LEAF, Some(top_span(&map, mid)));
        let mut chain = map.includers(leaf);
        assert_eq!(
            chain.next(),
            Some(Loc {
                file: mid,
                line: 2,
                column: 3
            })
        );
        assert_eq!(chain.next(), None);
        assert_eq!(chain.next(), None);
    }
}
