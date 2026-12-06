extern crate alloc;

mod collation;
mod comparer;
mod error;
mod gitignore;
mod logging;
mod sorter;

use crate::{error::CheckError, gitignore::Grouper};
use anyhow::{anyhow, Context, Result};
use clap::{CommandFactory, FromArgMatches, Parser};
use log::{debug, error};
use sorter::{Sorter, Strategy};
use std::{
    collections::hash_map::DefaultHasher,
    env::args_os,
    ffi::OsString,
    fs::{copy, File},
    hash::{Hash, Hasher},
    io::{self, stdout, BufRead, BufReader, BufWriter, Chain, Cursor, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use termimad::MadSkin;

const MAX_TERM_WIDTH: usize = 100;

#[derive(Parser)]
#[command(author, version, about)]
#[clap(max_term_width = MAX_TERM_WIDTH)]
#[clap(after_long_help = long_help())]
#[allow(clippy::struct_excessive_bools)]
struct Cli {
    /// The type of sorting to use.
    #[arg(short, long, value_enum)]
    sort: Strategy,
    /// The locale to use for sorting. If this is not specified the sorting is in codepoint order.
    #[arg(short, long, value_name = "CODE")]
    locale: Option<String>,
    /// Make the file contents unique, or check that they're unique when used with --check.
    #[arg(short, long)]
    unique: bool,
    /// A string that precedes comments. If this is set, lines starting with
    /// this string, ignoring any leading whitespace, are treated as comments.
    /// Comments will be preserved and come before the same line in the sorted
    /// output. If the comment is preceded by an empty line, that
    /// empty line will also be preserved, unless the comment is the first
    /// thing in the file. If the --unique flag is also set then only the
    /// comment from the first instance of a repeated line will be
    /// preserved. If the --reverse flag is also set then only the last
    /// instance's comment will be preserved.
    #[arg(long, value_name = "PREFIX")]
    comment_prefix: Option<String>,
    /// Sort case-insensitively. Note that many locales always do this so if
    /// you specify a locale you may get case-insensitive output regardless of
    /// this flag.
    #[arg(short, long)]
    case_insensitive: bool,
    /// Sort in reverse order.
    #[arg(short, long)]
    reverse: bool,
    /// Parse paths as Windows paths for path sort.
    #[arg(long)]
    windows: bool,
    /// Modify the file in place instead of making a backup.
    #[arg(short, long, group = "output")]
    in_place: bool,
    /// Print the sorted output to stdout instead of making a new file.
    #[arg(long, group = "output")]
    stdout: bool,
    /// Check that the file is sorted instead of sorting it. If it is not
    /// sorted, has duplicate lines when used with --unique, or has empty lines
    /// that are not followed by a comment, the exit status will be 1.
    #[arg(long, group = "output")]
    check: bool,
    /// The file to sort.
    file: PathBuf,
    /// Print debugging info while running.
    #[arg(long)]
    debug: bool,
}

fn main() {
    let status = match Cli::new_from_args(args_os()) {
        Ok(cli) => cli.run(),
        Err(e) => {
            if let Some(e) = e.downcast_ref::<clap::Error>() {
                e.exit()
            }
            error!("{e}");
            42
        }
    };
    std::process::exit(status);
}

/// The extended help for each sorting method is kept in `README.md` and pulled out of it here, so
/// that the two cannot drift apart. The markers are HTML comments, so they do not show up when
/// GitHub renders the file.
const SORTING_METHODS_START: &str = "<!-- sorting-methods -->";
const SORTING_METHODS_END: &str = "<!-- /sorting-methods -->";

fn long_help() -> String {
    const INTRO: &str = "There are a number of different sorting methods available.\n";

    let skin = MadSkin::default();
    let help = format!("{INTRO}\n{}", sorting_methods_from_readme());
    format!("{}", skin.text(&help, Some(MAX_TERM_WIDTH)))
}

/// Returns the part of `README.md` between the sorting-methods markers.
fn sorting_methods_from_readme() -> String {
    const README: &str = include_str!("../README.md");

    sorting_methods_from(README)
}

/// Returns the part of `readme` between the sorting-methods markers.
///
/// The README is baked in at compile time, so this cannot fail at runtime for a reason the tests
/// would not already have caught. A test checks that both markers are still there.
///
/// A Windows checkout can give the README `\r\n` line endings, so the start marker cannot include
/// a line ending and the text that comes back is normalized to `\n`.
fn sorting_methods_from(readme: &str) -> String {
    let start = readme
        .find(SORTING_METHODS_START)
        .expect("README.md has a sorting-methods start marker")
        + SORTING_METHODS_START.len();
    let end = readme[start..]
        .find(SORTING_METHODS_END)
        .expect("README.md has a sorting-methods end marker")
        + start;

    readme[start..end].trim().replace("\r\n", "\n")
}

impl Cli {
    fn new_from_args<I, T>(args: I) -> Result<Self>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        let command = Cli::command();
        Cli::from_arg_matches(&command.get_matches_from(args)).map_err(std::convert::Into::into)
    }

    fn run(&self) -> i32 {
        if let Err(e) = logging::init(self.debug) {
            error!("{e}");
            return 100;
        }

        if let Err(e) = self.validate_args() {
            error!("{e}");
            return 101;
        }

        if let Err(e) = self.execute() {
            error!("{e}");
            let status = match e.downcast::<CheckError>() {
                Ok(
                    CheckError::HasUnexpectedEmptyLines
                    | CheckError::NotSorted { .. }
                    | CheckError::NotUnique { .. },
                ) => 1,
                _ => 2,
            };
            return status;
        }

        0
    }

    fn validate_args(&self) -> Result<()> {
        if self.locale.is_some() && !self.sort.supports_locale() {
            return Err(anyhow!(
                "you cannot set a locale when sorting by {:?}",
                self.sort,
            ));
        }

        if self.windows && !self.sort.supports_path_type() {
            return Err(anyhow!(
                "you cannot pass the --windows flag when sorting {:?}",
                self.sort,
            ));
        }

        if self.reverse && !self.sort.supports_reverse() {
            return Err(anyhow!(
                "you cannot pass the --reverse flag when sorting {:?}, because reversing these files would change what they ignore",
                self.sort,
            ));
        }

        // Every line starts with an empty string, so an empty prefix would make every line a
        // comment and leave nothing to sort.
        if self.comment_prefix.as_deref() == Some("") {
            return Err(anyhow!("the comment prefix cannot be an empty string"));
        }

        if self.comment_prefix.is_some() && self.sort.keeps_file_structure() {
            return Err(anyhow!(
                "you cannot set a comment prefix when sorting {:?}, because comments are part of the format and are always left where they are",
                self.sort,
            ));
        }

        Ok(())
    }

    fn execute(&self) -> Result<()> {
        let sorter = Sorter::new(
            self.sort,
            self.locale.as_deref(),
            self.unique,
            self.case_insensitive,
            self.reverse,
            self.windows,
        )?;
        let contents = read_lines(&self.file, self.sort, self.comment_prefix.as_deref())?;
        if self.check {
            if contents.has_empty_lines {
                return Err(CheckError::HasUnexpectedEmptyLines.into());
            }
            if sorter.lines_are_sorted(&contents.lines)? {
                return Ok(());
            }
        }

        self.sort_lines(contents, &sorter)
    }

    fn sort_lines(&self, mut contents: FileContents, sorter: &Sorter) -> Result<()> {
        let orig_hash = if contents.has_empty_lines {
            None
        } else {
            Some(hash_lines(&contents.lines))
        };
        contents.lines = sorter.sort_lines(contents.lines)?;
        if !contents.has_empty_lines {
            let new_hash = hash_lines(&contents.lines);
            if orig_hash.unwrap() == new_hash && !self.stdout {
                debug!("file is already sorted");
                return Ok(());
            }
        }

        if self.stdout {
            return write_lines_to_writer(contents, &mut stdout());
        }

        if !self.in_place {
            let mut bak_file = self.file.clone();
            let ext = bak_file
                .extension()
                .map_or("", |e| e.to_str().unwrap_or(""));
            bak_file.set_extension(if ext.is_empty() {
                String::from("bak")
            } else {
                format!("{ext}.bak")
            });
            copy(&self.file, bak_file)?;
        }

        // If we don't make this in the same directory as the original file,
        // then the `persist` call later may fail because we may end up trying
        // to rename files across filesystems.
        let mut file = NamedTempFile::new_in(self.file.parent().unwrap())?;
        write_lines_to_writer(contents, &mut file)?;
        let temp_path = file.path().to_path_buf();
        file.persist(&self.file).with_context(|| {
            format!(
                "error renaming {} to {}",
                temp_path.display(),
                self.file.display(),
            )
        })?;

        Ok(())
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct SortableLine {
    line_number: usize,
    line: String,
    comment: Option<Comment>,
    /// Lines are sorted within a group and never moved across one. Every strategy but gitignore
    /// puts the whole file in a single group.
    group: usize,
    kind: LineKind,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum LineKind {
    /// A line that takes part in sorting.
    Sortable,
    /// A line that stays exactly where it is, and that `--unique` never removes. Only gitignore
    /// files have these.
    Fence,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Comment {
    is_preceded_by_empty_line: bool,
    lines: Vec<String>,
}

impl SortableLine {
    // These are only used in tests.
    #[allow(dead_code)]
    fn from_number_and_str(from: (usize, &str)) -> Self {
        Self::for_test(from.0, from.1, 0, LineKind::Sortable)
    }

    #[allow(dead_code)]
    fn for_test(line_number: usize, line: &str, group: usize, kind: LineKind) -> Self {
        Self {
            line_number,
            line: line.to_string(),
            comment: None,
            group,
            kind,
        }
    }
}

/// A file's lines, plus the things about the file itself that have to survive sorting.
struct FileContents {
    lines: Vec<SortableLine>,
    /// A comment block at the end of the file. It has no line after it to travel with, so it stays
    /// at the end.
    trailing_comment: Option<Comment>,
    has_empty_lines: bool,
    line_ending: &'static str,
    has_bom: bool,
}

/// What `lines_from_reader` found in a file.
#[derive(Debug, PartialEq)]
struct ReadLines {
    lines: Vec<SortableLine>,
    trailing_comment: Option<Comment>,
    has_empty_lines: bool,
}

fn read_lines<P: AsRef<Path>>(
    file: P,
    sort: Strategy,
    comment_prefix: Option<&str>,
) -> Result<FileContents> {
    let mut f = File::open(file.as_ref())?;
    let LineEndingChain {
        reader,
        line_ending,
        has_bom,
    } = determine_line_ending(&mut f)?;
    // Git only splits a gitignore file on `\n`, so one that uses a lone `\r` is a single pattern to
    // git, and `grouped_lines_from_reader` reads it as a single line. Writing a `\r` after that
    // line would change the pattern, since git only drops one `\r` from the end of a line. A `\n`
    // after it does not change the pattern.
    let line_ending = if sort.keeps_file_structure() && line_ending == "\r" {
        DEFAULT_LINE_ENDING
    } else {
        line_ending
    };
    let ReadLines {
        lines,
        trailing_comment,
        has_empty_lines,
    } = lines_from_reader(sort, comment_prefix, reader, line_ending)?;
    Ok(FileContents {
        lines,
        trailing_comment,
        has_empty_lines,
        line_ending,
        has_bom,
    })
}

fn lines_from_reader<R: Read>(
    sort: Strategy,
    comment_prefix: Option<&str>,
    read: R,
    line_ending: &str,
) -> Result<ReadLines> {
    if sort.keeps_file_structure() {
        // Nothing is dropped and nothing is an error, so there are never any unexpected empty lines
        // to report.
        return Ok(ReadLines {
            lines: grouped_lines_from_reader(read)?,
            trailing_comment: None,
            has_empty_lines: false,
        });
    }

    let mut lines = vec![];
    let mut comment: Option<Comment> = None;
    // How many empty lines came right before the current line.
    let mut empty_lines = 0;
    let mut has_empty_lines = false;

    for (i, line) in lines_of(read, line_ending).enumerate() {
        let line = line?;
        if line.is_empty() {
            empty_lines += 1;
            continue;
        }

        if comment_prefix.is_some() && line.trim().starts_with(comment_prefix.unwrap()) {
            if let Some(ref mut comment) = comment {
                // Blank lines between two comment lines are part of the comment block. Without
                // this they would be lost, and the line after the block would be flagged as
                // following an unexpected empty line.
                comment
                    .lines
                    .extend(std::iter::repeat_n(String::new(), empty_lines));
                comment.lines.push(line);
            } else {
                comment = Some(Comment {
                    lines: vec![line],
                    is_preceded_by_empty_line: empty_lines > 0,
                });
            }
            empty_lines = 0;
            continue;
        }

        // The last line was empty and this current line is not a comment.
        if empty_lines > 0 {
            has_empty_lines = true;
        }

        lines.push(SortableLine {
            line_number: i + 1,
            line,
            comment,
            group: 0,
            kind: LineKind::Sortable,
        });
        empty_lines = 0;
        comment = None;
    }
    Ok(ReadLines {
        lines,
        trailing_comment: comment,
        has_empty_lines,
    })
}

/// Reads a file whose own structure has to survive sorting. Every line is kept exactly as it was
/// read, including blank lines and comments, and each is tagged with the group it may be sorted
/// within.
///
/// The lines are always split on `\n`, whatever the file's line ending is, because that is what
/// git does. To git, a gitignore file that uses a lone `\r` is a single pattern with `\r`s in it.
/// Splitting that file on `\r` and sorting the pieces would change the pattern, so it stays one
/// line here and there is nothing in it to reorder.
fn grouped_lines_from_reader<R: Read>(read: R) -> Result<Vec<SortableLine>> {
    let mut grouper = Grouper::default();
    let mut lines = vec![];

    for (i, line) in BufReader::new(read).lines().enumerate() {
        let line = line?;
        let (group, kind) = grouper.next(&line);
        lines.push(SortableLine {
            line_number: i + 1,
            line,
            comment: None,
            group,
            kind,
        });
    }

    Ok(lines)
}

/// Splits what `read` holds into lines that end with `line_ending`.
///
/// `BufRead::lines` splits on `\n` and takes off a `\r` in front of it, which covers files that end
/// their lines with `\n` or `\r\n`. But it would read a file that ends its lines with a lone `\r`
/// as one long line, so that file gets split on the `\r` instead.
fn lines_of<'a, R: Read + 'a>(
    read: R,
    line_ending: &str,
) -> Box<dyn Iterator<Item = io::Result<String>> + 'a> {
    let reader = BufReader::new(read);
    if line_ending == "\r" {
        Box::new(reader.split(b'\r').map(|line| {
            line.and_then(|bytes| {
                String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
            })
        }))
    } else {
        Box::new(reader.lines())
    }
}

// Doing the uniqueness check here lets us avoid iterating over the lines yet
// another time while still avoiding rewriting an already sorted file.
fn hash_lines(lines: &[SortableLine]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for l in lines {
        l.hash(&mut hasher);
    }

    hasher.finish()
}

fn write_lines_to_writer<W: Write>(contents: FileContents, out: &mut W) -> Result<()> {
    let FileContents {
        lines,
        trailing_comment,
        line_ending,
        has_bom,
        ..
    } = contents;
    let mut bw = BufWriter::new(out);
    // A file that came in with a byte order mark gets it back. So does one whose first line starts
    // with a mark of its own, even when the file had none, because reading takes a mark off byte 0
    // without asking whose it is. Writing such a line bare would hand its mark to the file, and the
    // next read would eat it, turning `<BOM>x` into `x`. Our own mark in front keeps the line's
    // where it belongs. Sorting alone cannot put that line first in a gitignore file, since a mark
    // makes it a fence, but `--unique` can drop every line above it.
    if has_bom || first_line_written(&lines, trailing_comment.as_ref()).starts_with('\u{feff}') {
        bw.write_all(&UTF8_BOM)?;
    }
    let mut is_first = true;
    for l in lines {
        if let Some(comment) = l.comment {
            write_comment(&mut bw, comment, line_ending, is_first)?;
        }
        bw.write_all(l.line.as_bytes())?;
        bw.write_all(line_ending.as_bytes())?;
        is_first = false;
    }
    if let Some(comment) = trailing_comment {
        write_comment(&mut bw, comment, line_ending, is_first)?;
    }

    Ok(())
}

/// The first text that lands in the file, which is the first line's comment block when it has one,
/// or the trailing comment block when there are no lines.
fn first_line_written<'a>(
    lines: &'a [SortableLine],
    trailing_comment: Option<&'a Comment>,
) -> &'a str {
    let Some(first) = lines.first() else {
        return trailing_comment
            .and_then(|c| c.lines.first())
            .map_or("", String::as_str);
    };
    first
        .comment
        .as_ref()
        .and_then(|c| c.lines.first())
        .unwrap_or(&first.line)
}

fn write_comment<W: Write>(
    out: &mut W,
    comment: Comment,
    line_ending: &str,
    is_first: bool,
) -> Result<()> {
    // If the comment is the first thing in the file we don't preserve its leading empty line.
    if comment.is_preceded_by_empty_line && !is_first {
        out.write_all(line_ending.as_bytes())?;
    }
    for line in comment.lines {
        out.write_all(line.as_bytes())?;
        out.write_all(line_ending.as_bytes())?;
    }

    Ok(())
}

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// How much we read at a time while looking for the file's line ending. This is only a read size,
/// not a limit on how far we look.
const READ_CHUNK_SIZE: usize = 2048;

const LINE_ENDINGS: [&str; 3] = ["\r\n", "\n", "\r"];

/// What we use for a file that has no line ending of its own. Such a file holds at most one line,
/// so there is nothing in it to reorder and it is never rewritten in place. This only reaches a
/// file with `--stdout`.
const DEFAULT_LINE_ENDING: &str = "\n";

/// A reader for the whole file, plus what reading its first bytes settled.
struct LineEndingChain<'a> {
    /// The bytes already read, chained in front of the rest of the file, minus any BOM.
    reader: Chain<Cursor<Vec<u8>>, &'a mut File>,
    line_ending: &'static str,
    has_bom: bool,
}

/// Reads just far enough to see how the file ends its lines, then hands back a reader for the whole
/// file along with the answer.
///
/// A BOM belongs to the file, not to its first line. Git skips one when it reads a gitignore file,
/// so `<BOM>!foo` is a negation to git and not a pattern for a file whose name starts with a
/// BOM. We take it off here and `write_lines_to_writer` puts it back, which keeps it at the front
/// of the file however the lines are reordered.
fn determine_line_ending(file: &mut File) -> Result<LineEndingChain<'_>> {
    let mut buf = vec![];
    let mut chunk = [0; READ_CHUNK_SIZE];
    let mut line_ending = DEFAULT_LINE_ENDING;
    let longest_line_ending = LINE_ENDINGS.iter().map(|le| le.len()).max().unwrap();
    // Where the next search starts. Everything before it has been searched already, so only what a
    // new read brings in is looked at again. The one byte of overlap is there because the longest
    // line ending is two bytes, so a `\r\n` split across two reads still has its `\r` in the
    // window.
    let mut search_from = 0;

    loop {
        let read = file.read(&mut chunk)?;
        let at_eof = read == 0;
        buf.extend_from_slice(&chunk[..read]);

        if let Some(le) = line_ending_in(&buf, search_from, at_eof) {
            line_ending = le;
            break;
        }
        if at_eof {
            break;
        }
        search_from = buf.len().saturating_sub(longest_line_ending - 1);
    }

    let has_bom = buf.starts_with(&UTF8_BOM);
    if has_bom {
        buf.drain(..UTF8_BOM.len());
    }

    Ok(LineEndingChain {
        reader: Cursor::new(buf).chain(file),
        line_ending,
        has_bom,
    })
}

/// The first of `LINE_ENDINGS` that appears in `buf`, or `None` when we cannot answer from what we
/// have read so far.
///
/// The order matters. A file that ends its lines with `\r\n` also contains `\n`, and one that ends
/// them with either also contains bytes we would call a lone `\r` if we looked for that first.
///
/// A lone `\r` is only an answer once the whole file has been read without finding a `\n`. Before
/// that, a `\r` may be the first half of a `\r\n` that straddles two reads, or a stray `\r` in a
/// file whose first `\n` we have not reached yet. Guessing `\r` for that file would split it on
/// its stray `\r` and leave its real lines unsorted.
///
/// Only `buf[search_from..]` is searched for the endings that have a `\n`. Skipping the rest is
/// safe because the caller only moves `search_from` forward over bytes that have already been
/// searched without an answer, and it leaves enough overlap for a line ending that straddles two
/// reads. The search for a lone `\r` covers all of `buf`, since it has not been done before.
fn line_ending_in(buf: &[u8], search_from: usize, at_eof: bool) -> Option<&'static str> {
    for le in LINE_ENDINGS {
        let found = if le == "\r" {
            at_eof && buf_find_str(le, buf).is_some()
        } else {
            buf_find_str(le, &buf[search_from..]).is_some()
        };
        if found {
            return Some(le);
        }
    }
    None
}

fn buf_find_str(needle: &str, haystack: &[u8]) -> Option<usize> {
    let needle = needle.as_bytes();
    if needle.len() == 1 {
        return haystack.iter().position(|b| *b == needle[0]);
    }

    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod test {
    use crate::{CheckError, Cli};

    use super::{Comment, FileContents, LineEndingChain, LineKind, ReadLines, SortableLine};
    use crate::sorter::Strategy;
    use anyhow::Result;
    use std::{
        fs::{metadata, read_dir, read_to_string, write, File},
        io::{Read, Write},
        path::PathBuf,
    };
    use tempfile::tempdir;
    use test_case::test_case;
    use test_log::test;

    const WITH_COMMENTS: &str = r"
foo
bar
# comment 1
baz

# comment 2
quux
";

    const WITH_REPEATED_LINES: &str = r"
# first foo
foo
bar

# first baz
baz

# second foo
foo
quux

# second baz
baz
";

    // The extended help is cut out of `README.md`, so a rename or a stray edit to either marker
    // would quietly leave `--help` with no sorting methods in it at all.
    #[test]
    fn sorting_methods_come_from_the_readme() {
        let methods = super::sorting_methods_from_readme();
        assert!(
            methods.starts_with("### Text (`--sort text`)"),
            "the section starts at the first sorting method",
        );
        assert!(
            methods.ends_with("This sorting method accepts the `--reverse` flag."),
            "the section ends with the last sorting method",
        );
        assert!(
            !methods.contains("## Linting and Tidying this Code"),
            "the section stops before the rest of the README",
        );
    }

    // A Windows checkout can hand us a README with `\r\n` line endings, which is what broke this
    // the first time around.
    #[test]
    fn sorting_methods_survive_crlf_line_endings() {
        let readme = concat!(
            "# omegasort\r\n",
            "\r\n",
            "<!-- sorting-methods -->\r\n",
            "\r\n",
            "### Text (`--sort text`)\r\n",
            "\r\n",
            "This sorts each line.\r\n",
            "\r\n",
            "<!-- /sorting-methods -->\r\n",
            "\r\n",
            "## Linting and Tidying this Code\r\n",
        );
        assert_eq!(
            super::sorting_methods_from(readme),
            "### Text (`--sort text`)\n\nThis sorts each line.",
        );
    }

    #[allow(clippy::too_many_lines)]
    #[test]
    fn lines_from_reader() -> Result<()> {
        let lines = ["foo", "bar", "baz", "quux"]
            .map(|l| format!("{l}\n"))
            .join("");
        assert_eq!(
            lines_and_empties(None, lines.trim().as_bytes())?,
            (
                [(1, "foo"), (2, "bar"), (3, "baz"), (4, "quux")]
                    .into_iter()
                    .map(SortableLine::from_number_and_str)
                    .collect::<Vec<_>>(),
                false
            ),
        );

        let lines = ["foo", "", "bar", "", "baz", "quux"]
            .map(|l| format!("{l}\n"))
            .join("");
        assert_eq!(
            lines_and_empties(None, lines.trim().as_bytes())?,
            (
                [(1, "foo"), (3, "bar"), (5, "baz"), (6, "quux")]
                    .into_iter()
                    .map(SortableLine::from_number_and_str)
                    .collect::<Vec<_>>(),
                true,
            ),
            "empty lines are skipped",
        );

        assert_eq!(
            lines_and_empties(None, WITH_COMMENTS.trim_start().as_bytes())?,
            (
                vec![
                    SortableLine {
                        line_number: 1,
                        line: "foo".to_string(),
                        comment: None,
                        group: 0,
                        kind: LineKind::Sortable,
                    },
                    SortableLine {
                        line_number: 2,
                        line: "bar".to_string(),
                        comment: None,
                        group: 0,
                        kind: LineKind::Sortable,
                    },
                    SortableLine {
                        line_number: 3,
                        line: "# comment 1".to_string(),
                        comment: None,
                        group: 0,
                        kind: LineKind::Sortable,
                    },
                    SortableLine {
                        line_number: 4,
                        line: "baz".to_string(),
                        comment: None,
                        group: 0,
                        kind: LineKind::Sortable,
                    },
                    SortableLine {
                        line_number: 6,
                        line: "# comment 2".to_string(),
                        comment: None,
                        group: 0,
                        kind: LineKind::Sortable,
                    },
                    SortableLine {
                        line_number: 7,
                        line: "quux".to_string(),
                        comment: None,
                        group: 0,
                        kind: LineKind::Sortable,
                    },
                ],
                true,
            ),
        );

        assert_eq!(
            lines_and_empties(Some("#"), WITH_COMMENTS.trim_start().as_bytes())?,
            (
                vec![
                    SortableLine {
                        line_number: 1,
                        line: "foo".to_string(),
                        comment: None,
                        group: 0,
                        kind: LineKind::Sortable,
                    },
                    SortableLine {
                        line_number: 2,
                        line: "bar".to_string(),
                        comment: None,
                        group: 0,
                        kind: LineKind::Sortable,
                    },
                    SortableLine {
                        line_number: 4,
                        line: "baz".to_string(),
                        comment: Some(Comment {
                            lines: vec!["# comment 1".to_string()],
                            is_preceded_by_empty_line: false,
                        }),
                        group: 0,
                        kind: LineKind::Sortable,
                    },
                    SortableLine {
                        line_number: 7,
                        line: "quux".to_string(),
                        comment: Some(Comment {
                            lines: vec!["# comment 2".to_string()],
                            is_preceded_by_empty_line: true,
                        }),
                        group: 0,
                        kind: LineKind::Sortable,
                    },
                ],
                false
            ),
        );

        Ok(())
    }

    // Reads text lines, checking that nothing was left over as a trailing comment.
    fn lines_and_empties(
        comment_prefix: Option<&str>,
        input: &[u8],
    ) -> Result<(Vec<SortableLine>, bool)> {
        let read = super::lines_from_reader(Strategy::Text, comment_prefix, input, "\n")?;
        assert_eq!(read.trailing_comment, None, "no trailing comment");
        Ok((read.lines, read.has_empty_lines))
    }

    #[test_case(WITH_COMMENTS ; "comments are kept where they are")]
    #[test_case(WITH_REPEATED_LINES ; "repeated lines are all written back")]
    fn write_lines_to_writer(content: &str) -> Result<()> {
        let content = content.trim_start();
        let mut buf = vec![];
        let ReadLines { lines, .. } =
            super::lines_from_reader(Strategy::Text, Some("#"), content.as_bytes(), "\n")?;
        super::write_lines_to_writer(contents(lines, false), &mut buf)?;
        assert_eq!(unsafe { String::from_utf8_unchecked(buf) }, content);

        Ok(())
    }

    #[test]
    fn write_lines_to_writer_and_boms() -> Result<()> {
        let mut buf = vec![];
        let ReadLines { lines, .. } =
            super::lines_from_reader(Strategy::Text, None, "a\nb\n".as_bytes(), "\n")?;
        super::write_lines_to_writer(contents(lines, true), &mut buf)?;
        assert_eq!(
            unsafe { String::from_utf8_unchecked(buf) },
            "\u{feff}a\nb\n",
            "a file that had a BOM gets it back, in front of the first line",
        );

        let mut buf = vec![];
        let ReadLines { lines, .. } =
            super::lines_from_reader(Strategy::Text, None, "\u{feff}a\nb\n".as_bytes(), "\n")?;
        super::write_lines_to_writer(contents(lines, false), &mut buf)?;
        assert_eq!(
            unsafe { String::from_utf8_unchecked(buf) },
            "\u{feff}\u{feff}a\nb\n",
            "a first line that starts with a BOM gets one written in front of it, so that \
             reading the file back does not take the line's own BOM for the file's",
        );

        let mut buf = vec![];
        let ReadLines { lines, .. } =
            super::lines_from_reader(Strategy::Text, None, "\u{feff}a\nb\n".as_bytes(), "\n")?;
        super::write_lines_to_writer(contents(lines, true), &mut buf)?;
        assert_eq!(
            unsafe { String::from_utf8_unchecked(buf) },
            "\u{feff}\u{feff}a\nb\n",
            "one BOM for the file and one for the line, and no third one",
        );

        Ok(())
    }

    /// These tests only vary the lines and the BOM, so the rest of a `FileContents` is filled in
    /// with values that do not affect what is written.
    fn contents(lines: Vec<SortableLine>, has_bom: bool) -> FileContents {
        FileContents {
            lines,
            trailing_comment: None,
            has_empty_lines: false,
            line_ending: "\n",
            has_bom,
        }
    }

    #[test]
    fn determine_line_ending() -> Result<()> {
        let mut long_str = "Lorem ipsum dolor sit amet".repeat(100);
        long_str.push('\n');

        // A `\r` sitting on the last byte of a read cannot be judged until the byte after it has
        // been read too, so these two put one exactly there.
        let mut crlf_across_reads = "x".repeat(super::READ_CHUNK_SIZE - 1);
        crlf_across_reads.push_str("\r\nconsectetur adipiscing elit\r\n");
        let mut cr_across_reads = "x".repeat(super::READ_CHUNK_SIZE - 1);
        cr_across_reads.push_str("\rconsectetur adipiscing elit\r");

        // A BOM sits at the front of the file and the line ending is only found on the second read,
        // so the two have to survive each other.
        let mut bom_across_reads = String::from("\u{feff}");
        bom_across_reads.push_str(&"x".repeat(super::READ_CHUNK_SIZE));
        bom_across_reads.push('\n');

        // The file is exactly one read long and ends with a `\r`, so it takes the read that returns
        // nothing to settle what that `\r` is.
        let mut cr_at_end_of_file = String::from("b");
        cr_at_end_of_file.push_str(&"x".repeat(super::READ_CHUNK_SIZE - 2));
        cr_at_end_of_file.push('\r');

        // The same goes for a stray `\r` when the first `\n` only shows up on a later read. The
        // `\r` is all the first read has, but it still must not be taken as the answer.
        let mut stray_cr_before_late_lf = String::from("a\rb");
        stray_cr_before_late_lf.push_str(&"x".repeat(super::READ_CHUNK_SIZE));
        stray_cr_before_late_lf.push_str("\nzebra\napple\n");

        // The third element is whether the file starts with a BOM, which `determine_line_ending`
        // reports so that it can be written back later.
        let tests: &[(&str, &str, bool)] = &[
            (
                "Lorem ipsum dolor sit amet\nconsectetur adipiscing elit",
                "\n",
                false,
            ),
            (
                "Lorem ipsum dolor sit amet\rconsectetur adipiscing elit",
                "\r",
                false,
            ),
            (
                "Lorem ipsum dolor sit amet\r\nconsectetur adipiscing elit",
                "\r\n",
                false,
            ),
            (
                "\u{feff}Lorem ipsum dolor sit amet\nconsectetur adipiscing elit",
                "\n",
                true,
            ),
            (
                "Lorem ipsum\u{feff} dolor sit amet\nconsectetur adipiscing elit",
                "\n",
                false,
            ),
            // A file with no line ending at all holds one line, so there is nothing to reorder in
            // it and nothing to work out. We say `\n` and carry on rather than refusing to sort it.
            (
                "Lorem ipsum dolor sit amet\tconsectetur adipiscing elit",
                "\n",
                false,
            ),
            // A stray `\r` inside a line does not make this a `\r`-terminated file. Splitting it on
            // that `\r` would leave its real lines unsorted, so `\n` has to win.
            ("a\rb\nc\n", "\n", false),
            (stray_cr_before_late_lf.as_str(), "\n", false),
            ("", "\n", false),
            ("\u{feff}", "\n", true),
            // The line ending can sit past the first read. We keep reading until we find one
            // instead of giving up.
            (long_str.as_str(), "\n", false),
            (crlf_across_reads.as_str(), "\r\n", false),
            (cr_across_reads.as_str(), "\r", false),
            (bom_across_reads.as_str(), "\n", true),
            (cr_at_end_of_file.as_str(), "\r", false),
        ];

        for t in tests {
            let dir = tempdir()?;
            let mut filename = dir.path().to_path_buf();
            filename.push("le-test");

            let mut file = File::create(&filename)?;
            write!(file, "{}", t.0)?;
            drop(file);

            let mut file = File::open(&filename)?;
            let LineEndingChain {
                mut reader,
                line_ending,
                has_bom,
            } = super::determine_line_ending(&mut file)?;
            assert_eq!(line_ending, t.1, "line ending for {:?}", t.0);
            assert_eq!(has_bom, t.2, "BOM for {:?}", t.0);

            let mut rest = String::new();
            reader.read_to_string(&mut rest)?;
            assert_eq!(
                rest,
                t.0.strip_prefix('\u{feff}').unwrap_or(t.0),
                "the reader hands back the file with any leading BOM taken off",
            );
        }

        Ok(())
    }

    fn validate_gitignore_args(extra: &[&str]) -> Result<()> {
        let mut args = vec![
            String::from("omegasort"),
            String::from("--sort"),
            String::from("gitignore"),
        ];
        args.extend(extra.iter().map(ToString::to_string));
        args.push(String::from("ignored.txt"));
        Cli::new_from_args(args)?.validate_args()
    }

    #[test]
    fn an_empty_comment_prefix_is_rejected() -> Result<()> {
        let cli = Cli::new_from_args(["omegasort", "--sort", "text", "--comment-prefix", "", "f"])?;
        assert!(cli.validate_args().is_err());

        Ok(())
    }

    #[test_case(&["--reverse"] ; "reverse")]
    #[test_case(&["--windows"] ; "windows")]
    #[test_case(&["--comment-prefix", "#"] ; "comment prefix")]
    fn gitignore_rejects_flags_that_do_not_fit_the_format(extra: &[&str]) {
        assert!(
            validate_gitignore_args(extra).is_err(),
            "{extra:?} is rejected when sorting a gitignore file",
        );
    }

    #[test_case(&[] ; "no extra flags")]
    #[test_case(&["--unique"] ; "unique")]
    #[test_case(&["--case-insensitive"] ; "case insensitive")]
    #[test_case(&["--locale", "en-US"] ; "locale")]
    fn gitignore_accepts_flags_that_fit_the_format(extra: &[&str]) {
        assert!(
            validate_gitignore_args(extra).is_ok(),
            "{extra:?} is accepted when sorting a gitignore file",
        );
    }

    #[test]
    fn a_bom_stays_at_the_front_of_the_file() -> Result<()> {
        let sorted = |strategy: &str, extra: &[&str], content: &str| -> Result<String> {
            let td = tempdir()?;
            let mut filename = td.path().to_path_buf();
            filename.push("input.txt");
            write(&filename, content)?;

            let mut args = vec![
                String::from("omegasort"),
                String::from("--sort"),
                String::from(strategy),
                String::from("--in-place"),
            ];
            args.extend(extra.iter().map(|a| String::from(*a)));
            args.push(filename.to_string_lossy().to_string());
            Cli::new_from_args(args)?.execute()?;

            Ok(read_to_string(filename)?)
        };

        assert_eq!(
            sorted("gitignore", &[], "\u{feff}zebra\napple\n")?,
            "\u{feff}apple\nzebra\n",
            "the BOM does not travel with the line it was in front of",
        );
        assert_eq!(
            sorted("text", &[], "\u{feff}zebra\napple\n")?,
            "\u{feff}apple\nzebra\n",
            "every sorting method leaves the BOM at the front, not just this one",
        );
        assert_eq!(
            sorted("gitignore", &[], "\u{feff}!foo\n!bar\nbaz\n")?,
            "\u{feff}!bar\n!foo\nbaz\n",
            "the first line is a negation, as it is to git, so it groups with the next one",
        );
        assert_eq!(
            sorted("gitignore", &[], "zb\nza\n\u{feff}x\nb\na\n")?,
            "za\nzb\n\u{feff}x\na\nb\n",
            "a BOM after the first line is part of the pattern, so that line stays where it is \
             and splits the run in two. Sorting it to the front would turn a `<BOM>!foo` into \
             the negation `!foo` and change what the file ignores.",
        );
        assert_eq!(
            sorted("gitignore", &["--unique"], "a\n\u{feff}x\na\n")?,
            "\u{feff}\u{feff}x\na\n",
            "--unique can drop every line above a BOM line and leave it first. It gets a BOM \
             written in front of it so that git still reads it as a pattern for a file whose \
             name starts with a mark, not as the pattern `x`.",
        );
        assert_eq!(
            sorted("text", &["--locale", "en-US"], "zzz\n\u{feff}aaa\n")?,
            "\u{feff}\u{feff}aaa\nzzz\n",
            "a collator can sort a BOM line to the front of a file that had no BOM, so this is \
             not only a gitignore problem. Without the extra BOM the line would lose its own.",
        );

        Ok(())
    }

    // Passing `--check` in `extra` leaves off `--in-place`, since the two cannot be given
    // together, and returns the file as `--check` left it.
    fn sorted_in_place(strategy: &str, extra: &[&str], content: &str) -> Result<String> {
        let td = tempdir()?;
        let mut filename = td.path().to_path_buf();
        filename.push("input.txt");
        write(&filename, content)?;

        let mut args = vec![
            String::from("omegasort"),
            String::from("--sort"),
            String::from(strategy),
        ];
        if !extra.contains(&"--check") {
            args.push(String::from("--in-place"));
        }
        args.extend(extra.iter().map(|a| String::from(*a)));
        args.push(filename.to_string_lossy().to_string());
        Cli::new_from_args(args)?.execute()?;

        Ok(read_to_string(filename)?)
    }

    // Reading used to split lines on `\n` alone, so a file that ends its lines with a lone `\r` was
    // one long line. It was never sorted, `--check` always passed, and writing it out added an
    // extra `\r` at the end.
    #[test_case("text", &[], "b\ra\r", "a\rb\r" ; "text")]
    #[test_case("text", &["--comment-prefix", "#"], "b\r# c\ra\r", "# c\ra\rb\r" ; "text with comments")]
    fn a_file_with_lone_cr_line_endings_is_sorted(
        strategy: &str,
        extra: &[&str],
        input: &str,
        expect: &str,
    ) -> Result<()> {
        assert_eq!(sorted_in_place(strategy, extra, input)?, expect);

        let mut check = extra.to_vec();
        check.push("--check");
        assert!(
            sorted_in_place(strategy, &check, input).is_err(),
            "--check fails on the unsorted file",
        );
        assert_eq!(
            sorted_in_place(strategy, &check, expect)?,
            expect,
            "--check passes on the sorted file",
        );

        Ok(())
    }

    // Git only splits a gitignore file on `\n`, so to git this file is one pattern. Sorting its
    // pieces would change what that pattern is.
    #[test]
    fn a_gitignore_file_with_lone_cr_line_endings_is_left_alone() -> Result<()> {
        let input = "b\ra\r";
        assert_eq!(sorted_in_place("gitignore", &[], input)?, input);
        assert_eq!(
            sorted_in_place("gitignore", &["--unique"], "a\ra\r")?,
            "a\ra\r",
            "--unique does not see two lines either",
        );
        assert_eq!(
            sorted_in_place("gitignore", &["--check"], input)?,
            input,
            "--check passes, since there is only one line",
        );

        // `--stdout` is the only way such a file is written out, since it is never reordered.
        for content in ["b\ra\r", "\u{feff}b\ra\r"] {
            let td = tempdir()?;
            let mut filename = td.path().to_path_buf();
            filename.push("input.txt");
            write(&filename, content)?;
            let contents = super::read_lines(&filename, Strategy::Gitignore, None)?;
            let mut buf = vec![];
            super::write_lines_to_writer(contents, &mut buf)?;
            assert_eq!(
                String::from_utf8(buf)?,
                format!("{content}\n"),
                "written out, the line is followed by a newline and not by another carriage return",
            );
        }

        Ok(())
    }

    // A comment block is kept by attaching it to the line after it, and one at the end of the file
    // has no line after it. It used to be dropped.
    #[test_case("b\na\n# end\n", "a\nb\n# end\n" ; "a comment at the end")]
    #[test_case("b\na\n\n# end\n# more\n", "a\nb\n\n# end\n# more\n" ; "a comment block at the end after a blank line")]
    #[test_case("# only\n", "# only\n" ; "a file of nothing but a comment")]
    fn a_comment_at_the_end_of_the_file_is_kept(input: &str, expect: &str) -> Result<()> {
        assert_eq!(
            sorted_in_place("text", &["--comment-prefix", "#"], input)?,
            expect,
        );

        Ok(())
    }

    // A blank line inside a comment block is part of the block, so it is kept, and it is not an
    // unexpected empty line for `--check`.
    #[test]
    fn a_blank_line_between_comment_lines_is_kept() -> Result<()> {
        let input = "z\n# a\n\n# b\nfoo\n";
        assert_eq!(
            sorted_in_place("text", &["--comment-prefix", "#"], input)?,
            "# a\n\n# b\nfoo\nz\n",
        );
        assert_eq!(
            sorted_in_place("text", &["--comment-prefix", "#"], "z\n# a\n\n\n# b\nfoo\n")?,
            "# a\n\n\n# b\nfoo\nz\n",
            "every blank line in the block is kept, since --check accepts them all",
        );
        assert_eq!(
            sorted_in_place(
                "text",
                &["--comment-prefix", "#", "--check"],
                "# a\n\n# b\nfoo\n"
            )?,
            "# a\n\n# b\nfoo\n",
            "--check passes",
        );

        Ok(())
    }

    // A file with no line ending in it holds at most one line, so there is nothing in it to
    // reorder. Sorting it used to fail outright because we could not work out what to end its
    // lines with.
    #[test_case("text", &[] ; "text")]
    #[test_case("text", &["--check"] ; "text with check")]
    #[test_case("gitignore", &[] ; "gitignore")]
    #[test_case("gitignore", &["--unique"] ; "gitignore with unique")]
    fn a_file_with_no_line_ending_is_not_an_error(strategy: &str, extra: &[&str]) -> Result<()> {
        assert_eq!(
            sorted_in_place(strategy, extra, "foo")?,
            "foo",
            "one line with no line ending after it is left alone by --sort {strategy} {extra:?}",
        );
        assert_eq!(
            sorted_in_place(strategy, extra, "")?,
            "",
            "an empty file is left alone by --sort {strategy} {extra:?}",
        );

        Ok(())
    }

    // Writing is the one place the fallback line ending is visible, and `--stdout` is the only way
    // to reach it, since a file that cannot be reordered is never rewritten.
    #[test]
    fn a_file_with_no_line_ending_gets_the_fallback_when_it_is_written_out() -> Result<()> {
        let td = tempdir()?;
        let mut filename = td.path().to_path_buf();
        filename.push("input.txt");
        write(&filename, "foo")?;
        let contents = super::read_lines(&filename, Strategy::Text, None)?;
        assert_eq!(contents.line_ending, "\n", "the fallback line ending");
        let mut buf = vec![];
        super::write_lines_to_writer(contents, &mut buf)?;
        assert_eq!(
            String::from_utf8(buf)?,
            "foo\n",
            "written out, the line gets a newline after it like every other line does",
        );

        Ok(())
    }

    #[test]
    fn a_crlf_file_is_not_mistaken_for_one_that_uses_a_lone_cr() -> Result<()> {
        // The `\r` of this file's first `\r\n` is the last byte of the first read, so its `\n` is
        // only seen on the next one. Calling that `\r` a line ending of its own would join every
        // line back together with a `\r`, which most tools then read as a single line.
        let long_line = "x".repeat(super::READ_CHUNK_SIZE - 1);
        let content = format!("{long_line}\r\nzebra\r\napple\r\n");

        let td = tempdir()?;
        let mut filename = td.path().to_path_buf();
        filename.push("input.txt");
        write(&filename, &content)?;

        Cli::new_from_args(vec![
            String::from("omegasort"),
            String::from("--sort"),
            String::from("text"),
            String::from("--in-place"),
            filename.to_string_lossy().to_string(),
        ])?
        .execute()?;

        assert_eq!(
            read_to_string(&filename)?,
            format!("apple\r\n{long_line}\r\nzebra\r\n"),
            "the file keeps its CRLF line endings and its three lines",
        );

        Ok(())
    }

    #[test]
    fn a_stray_cr_does_not_make_a_file_one_that_uses_a_lone_cr() -> Result<()> {
        // The first read has a `\r` and no `\n`, since the first line is longer than one read.
        // Taking that `\r` as the line ending would split the file there and leave the lines that
        // end with `\n` unsorted.
        let long_line = format!("y\r{}", "y".repeat(super::READ_CHUNK_SIZE));
        let content = format!("{long_line}\nzebra\napple\n");

        assert_eq!(
            sorted_in_place("text", &[], &content)?,
            format!("apple\n{long_line}\nzebra\n"),
            "the file keeps its LF line endings and its three lines",
        );

        Ok(())
    }

    #[test]
    fn bak_file_by_default() -> Result<()> {
        let td = tempdir()?;
        let mut filename = td.path().to_path_buf();
        filename.push("input.txt");
        let orig_content = "foo\nbar\nbaz\n";
        write(&filename, orig_content)?;

        let cli = Cli::new_from_args([
            String::from("omegasort"),
            String::from("--sort"),
            String::from("text"),
            filename.to_string_lossy().to_string(),
        ])?;

        cli.execute()?;

        let mut new_filename = td.path().to_path_buf();
        new_filename.push("input.txt.bak");

        assert_eq!(read_to_string(new_filename)?, orig_content);
        assert_eq!(read_to_string(filename)?, "bar\nbaz\nfoo\n");

        Ok(())
    }

    #[test]
    fn do_not_rewrite_sorted_file() -> Result<()> {
        let td = tempdir()?;
        let mut filename = td.path().to_path_buf();
        filename.push("input.txt");
        write(&filename, "bar\nbaz\nfoo\n")?;

        let orig_meta = metadata(&filename)?;

        let cli = Cli::new_from_args([
            String::from("omegasort"),
            String::from("--sort"),
            String::from("text"),
            String::from("--in-place"),
            filename.to_string_lossy().to_string(),
        ])?;

        cli.execute()?;

        let new_meta = metadata(&filename)?;
        assert_eq!(orig_meta.modified()?, new_meta.modified()?);

        Ok(())
    }

    #[test]
    fn integration() -> Result<()> {
        let mut test_case_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        test_case_dir.push("./src/test-cases");

        let paths = read_dir(test_case_dir)?;
        let mut files = vec![];
        for path in paths {
            let path = path?.path();
            if let Some(ext) = path.extension() {
                if ext.to_string_lossy() == "test" {
                    files.push(path);
                }
            }
        }

        files.sort();
        for file in files {
            run_one_integration_test(file)?;
        }

        Ok(())
    }

    fn run_one_integration_test(path: PathBuf) -> Result<()> {
        println!("{}", path.file_name().unwrap().to_string_lossy());

        let case = read_to_string(path)?.replace('\r', "");
        let mut elts = case.split("####\n");
        let mut args = vec![String::from("omegasort")];
        args.append(
            &mut elts
                .next()
                .unwrap()
                .trim()
                .split(' ')
                .map(String::from)
                .collect::<Vec<_>>(),
        );
        let expected_check_failure = elts.next().unwrap().trim();
        let input = elts.next().unwrap().trim_start();
        let expect = elts.next().unwrap().trim_start();

        let td = tempdir()?;
        let mut filename = td.path().to_path_buf();
        filename.push("input.txt");
        write(&filename, input)?;

        let mut check_args = args.clone();
        check_args.append(&mut vec![
            String::from("--check"),
            filename.to_string_lossy().to_string(),
        ]);

        let cli = Cli::new_from_args(check_args)?;
        let res = cli.execute();
        assert!(
            res.is_err(),
            "file is not sorted so --check should not pass",
        );
        let e = res.unwrap_err();
        let dc = e.downcast_ref::<CheckError>();
        assert!(dc.is_some(), "got a CheckError from execute: {e}");
        let check_error = dc.unwrap();
        match expected_check_failure {
            "HasUnexpectedEmptyLines" => assert!(
                matches!(check_error, CheckError::HasUnexpectedEmptyLines),
                "check_error ({check_error:?}) is a HasUnexpectedEmptyLines error"
            ),
            "NotSorted" => assert!(
                matches!(check_error, CheckError::NotSorted { .. }),
                "check_error ({check_error:?}) is a NotSorted error "
            ),
            "NotUnique" => assert!(
                matches!(check_error, CheckError::NotUnique { .. }),
                "check_error ({check_error:?}) is a NotUnique error from --check"
            ),
            _ => unreachable!(
                "unexpected expected_check_failure value in test file: {expected_check_failure}"
            ),
        }

        let mut sort_args = args.clone();
        sort_args.append(&mut vec![
            String::from("--in-place"),
            filename.to_string_lossy().to_string(),
        ]);
        let cli = Cli::new_from_args(sort_args)?;
        let res = cli.execute();
        assert!(res.is_ok(), "no error sorting file: {res:?}");

        assert_eq!(read_to_string(&filename)?, expect);

        // What the sorter produced has to pass the sorter's own check, and sorting it a second time
        // has to leave it alone. Without this a case can pass while `--check` still rejects the
        // output it asked for.
        let mut recheck_args = args.clone();
        recheck_args.append(&mut vec![
            String::from("--check"),
            filename.to_string_lossy().to_string(),
        ]);
        let res = Cli::new_from_args(recheck_args)?.execute();
        assert!(res.is_ok(), "sorted output passes --check: {res:?}");

        let mut resort_args = args;
        resort_args.append(&mut vec![
            String::from("--in-place"),
            filename.to_string_lossy().to_string(),
        ]);
        Cli::new_from_args(resort_args)?.execute()?;
        assert_eq!(
            read_to_string(&filename)?,
            expect,
            "sorting the output again does not change it",
        );

        Ok(())
    }
}
