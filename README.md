# What is this?

Omegasort is a text file sorting tool that aims to be the last sorting tool you'll need.

I wrote this because I like to keep various types of files in a sorted order (`.gitignore` files,
lists of spelling stopwords, etc.) and I wanted a tool I could call as part of my commit hooks and
CI (using [precious](https://github.com/houseabsolute/precious)).

## Installation

There are several ways to install this tool.

### Use ubi

Install my [universal binary installer (ubi)](https://github.com/houseabsolute/ubi) tool and you can
use it to download `omegasort` and many other tools.

```
$> ubi --project houseabsolute/omegasort --in ~/bin
```

### Binary Releases

You can grab a binary release from the
[releases page](https://github.com/houseabsolute/omegasort/releases). Untar the tarball and put the
executable it contains somewhere in your path and you're good to go.

## usage: `omegasort [<flags>] <file>`

### Flags:

| Short | Long                      | Description                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| ----- | ------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `-s`  | `--sort <SORT>`           | The type of sorting to use. See below for options.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `-l`  | `--locale <CODE>`         | The locale to use for sorting. If this is not specified the sorting is in codepoint order.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `-u`  | `--unique`                | Make the file contents unique, or check that they're unique when used with `--check`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
|       | `--comment-prefix PREFIX` | A string that precedes comments. If this is set, lines starting with this string, ignoring any leading whitespace, are treated as comments. Comments will be preserved and come before the same line in the sorted output. If the comment is preceded by an empty line, that empty line will also be preserved, unless the comment is the first thing in the file. If the `--unique` flag is also set then only the comment from the first instance of a repeated line will be preserved. If the `--reverse` flag is also set then only the last instance's comment will be preserved. Not accepted with `--sort gitignore`, which always handles `#` comments. |
| `-c`  | `--case-insensitive`      | Sort case-insensitively. Note that many locales always do this so if you specify a locale you may get case-insensitive output regardless of this flag.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `-r`  | `--reverse`               | Sort in reverse order. Not accepted with `--sort gitignore`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
|       | `--windows`               | Parse paths as Windows paths for `--sort path`. Not accepted with `--sort gitignore`, where `/` is always the separator.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `-i`  | `--in-place`              | Modify the file in place instead of making a backup.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
|       | `--stdout`                | Print the sorted output to stdout instead of making a new file.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
|       | `--check`                 | Check that the file is sorted instead of sorting it. If it is not sorted, has duplicate lines when used with `--unique`, or has empty lines that are not followed by a comment, the exit status will be 1.                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
|       | `--debug`                 | Print out debugging info while running.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `-h`  |                           | Show help summary.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
|       | `--help`                  | Show extended help with details about each sorting type.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `-V`  | `--version`               | Show application version.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |

### Positional Args:

- `<file>` The file to sort.

## Sorting Options:

- `text` - sort the file as text according to the specified locale
- `numbered-text` - sort the file assuming that each line starts with a numeric prefix, then fall
  back to sorting by text according to the specified locale
- `datetime-text` - sort the file assuming that each line starts with a date or datetime prefix,
  then fall back to sorting by text according to the specified locale
- `path` - sort the file assuming that each line is a path, sorted so that deeper paths come after
  shorter
- `gitignore` - sort the file assuming that each line is a gitignore pattern, sorting within the
  blocks the file is already divided into so that what it ignores cannot change
- `ip` - sort the file assuming that each line is an IP address
- `network` - sort the file assuming that each line is a network in CIDR form

<!-- sorting-methods -->

### Text (`--sort text`)

This sorts each line of the file as text without any special parsing. The exact sorting is
determined by the `--locale`, `--case-insensitive`, and `--reverse` flags.

### Numbered Text (`--sort numbered-text`)

This assumes that each line of the file starts with a numeric value, optionally followed by
non-numeric text.

Lines should not have any leading space before the number. The number can either be an integer
(including 0) or a simple float (no scientific notation).

The number can be negative. A `-` only counts as a minus sign when a digit comes right after it, so
`-5 apples` starts with a number but `- 5 apples` and `-foo` do not. A leading `+` is not treated as
part of a number.

The lines will be sorted numerically first. If two lines have the same number they will be sorted by
text as above.

Lines without numbers always sort after lines with numbers.

This sorting method accepts the `--locale`, `--case-insensitive`, and `--reverse` flags.

### Datetime (`--sort datetime-text`)

This sorting method assumes that each line starts with a date or datetime. It recognizes these
formats:

- **ISO 8601 and RFC 3339.** A date, optionally followed by a time and then an offset or time zone
  name.
  - The date is `YYYY-MM-DD`, or `YYYYMMDD` with no dashes.
  - The time comes after a `T` or after whitespace. It is `HH:MM`, optionally followed by `:SS` and
    then up to 9 digits of fractional seconds, like `19:13:16.123`. After a `T`, the time can also
    be just the hour, like `T19`, or have no colons, like `T191316`.
  - The offset comes after the time. It is either `Z` for UTC, or `+` or `-` followed by the hours
    and minutes ahead of or behind UTC. The hours and minutes can be written `HH:MM` or `HHMM`, like
    `-05:00` or `+0530`. When the minutes are zero, they can be left off, like `-05`. There can be
    whitespace before a `+` or `-` offset, like `19:13:16 +0200`, but then the minutes cannot be
    left off.
  - The time zone name comes in square brackets after the time or offset, like `[America/Chicago]`.
- **Dates with the year first.** A 4-digit year, then the month, then the day, separated by `-`,
  `/`, or `.`. The month and day can have one or two digits. These dates cannot have a time after
  them.
- **RFC 2822.** The format used in email headers. The day of the week is optional, but if it is
  there, it must match the date. The datetime must end with an offset like `+0200` or one of the
  time zone names `UT`, `UTC`, `GMT`, `EST`, `EDT`, `CST`, `CDT`, `MST`, `MDT`, `PST`, or `PDT`. No
  other time zone names or letters are recognized.

These examples show how each format is read. Every one of them is the same instant, 19:13:16 UTC on
August 27, 2019, except for the dates with no time, which are midnight UTC on that day.

| Line starts with                             | Notes                                       |
| -------------------------------------------- | ------------------------------------------- |
| `2019-08-27T19:13:16Z`                       |                                             |
| `2019-08-27T21:13:16+02:00`                  |                                             |
| `2019-08-27T21:13:16+0200`                   |                                             |
| `2019-08-27 21:13:16 +0200`                  | Whitespace before the offset                |
| `2019-08-27T19:13:16`                        | No offset, so it is UTC                     |
| `2019-08-27 19:13:16`                        | Whitespace instead of `T`                   |
| `2019-08-27T19:13:16.000Z`                   | Fractional seconds                          |
| `2019-08-27T14:13:16[America/Chicago]`       | Time zone name                              |
| `2019-08-27T14:13:16-05:00[America/Chicago]` | Offset and time zone name, which must agree |
| `20190827T191316Z`                           | No dashes or colons                         |
| `Tue, 27 Aug 2019 19:13:16 +0000`            | RFC 2822                                    |
| `27 Aug 2019 21:13:16 +0200`                 | RFC 2822 with no day of the week            |
| `2019-08-27`, `20190827`                     | Date only, so it is midnight UTC            |
| `2019-8-27`, `2019/08/27`, `2019.8.27`       | Date only, so it is midnight UTC            |

These are not recognized as datetimes, so a line that starts with one of them is sorted as a line
without a datetime:

| Line starts with                                      | Why                                    |
| ----------------------------------------------------- | -------------------------------------- |
| `19:13:16`                                            | No date                                |
| `2019-08`                                             | No day                                 |
| `8/27/2019`, `27.8.2019`                              | The year is not first                  |
| `2019-08-27T19:13:16+09:00[America/Chicago]`          | The offset and time zone name disagree |
| `Wed, 27 Aug 2019 19:13:16 +0000`                     | August 27, 2019 was a Tuesday          |
| `27 Aug 2019 19:13:16 Z`, `27 Aug 2019 19:13:16 CEST` | Not an offset or a known zone name     |
| `1566933196`                                          | Unix timestamps are not recognized     |

In some lines, only part of the text at the start is read as the datetime, and the rest is part of
the text after it:

| Line starts with                    | Read as the datetime                |
| ----------------------------------- | ----------------------------------- |
| `2019-08-27T19:13:16 -05`           | `2019-08-27T19:13:16`, which is UTC |
| `2019-08-27T19:13:16Z +0200`        | `2019-08-27T19:13:16Z`              |
| `27 Aug 2019 21:13:16 +0200 (CEST)` | `27 Aug 2019 21:13:16 +0200`        |
| `2019-08-27 19`                     | `2019-08-27`                        |
| `2019-08-27 7:13`                   | `2019-08-27`                        |
| `2019/08/27 19:13:16`               | `2019/08/27`                        |

Lines should not have any leading space before the datetime.

The lines will be sorted by datetime first. If two lines have the same datetime they will be sorted
by the text after it, as above.

Lines without datetimes always sort after lines with datetimes.

This sorting method accepts the `--locale`, `--case-insensitive`, and `--reverse` flags.

### Path (`--sort path`)

Each line is treated as a path.

The paths are sorted by the following rules:

- Absolute paths come before relative.
- Paths are sorted by depth before sorting by the path content, so /z comes before /a/a.
- If you pass the `--windows` flag, then paths with drive letters or UNC names are sorted based on
  that prefix first. Paths with drive letters or UNC names sort before paths without them.

This sorting method accepts the `--locale`, `--case-insensitive`, and `--reverse` flags in addition
to the `--windows` flag.

### Gitignore (`--sort gitignore`)

Each line is treated as a gitignore pattern.

Git uses the _last_ pattern matching a path to decide whether that path is ignored, so moving one
line past another can change what a file ignores. To make that impossible, this sorting method
breaks a file into blocks and lines are only ever sorted within a block. A blank line, a comment, a
line starting with a byte order mark, and every switch between a line starting with and without `!`
marks the boundary between blocks. A line is never moved across a boundary.

A run of consecutive `!` lines is a new block, and these lines are sorted within the block. These
blocks are left in place relative to other blocks.

Sorting a `.gitignore` file this way never changes what it ignores, whatever the patterns are. It
also means the sort stops at the boundaries the author drew, so a file organized into blocks is
tidied block by block instead of being flattened into one list.

Within a block, patterns are sorted as text by these rules:

- The leading `!`, any leading `/`, and any trailing `/` are ignored when comparing. This means that
  `foo`, `/foo`, `foo/`, and `!foo` each sort where the name alone would, instead of being scattered
  by their punctuation.
- A leading `**/` or `/**/` is ignored too, but only when a single name follows it, since git
  documents `**/foo` as meaning the same thing as `foo`. A pattern like `**/a/b` keeps its prefix,
  because it matches `b` in any `a` directory while `a/b` is anchored to the top of the tree.
- Spaces at the end of a line are ignored, since git strips them, so a pattern written with spaces
  after it sorts where it would without them. A space escaped with a `\` is part of the pattern and
  is kept.
- If two patterns are otherwise equal, anchored patterns (those starting with `/`) come first, then
  directory-only patterns (those ending with `/`), then patterns without a `**/` prefix.
- A leading `\!` or `\#` is an escape, so those lines are sorted by the literal `!` or `#` and are
  not treated as negations.

So this file:

```gitignore
# Build output
/target/
*.log

# Keep the checked-in log
!important.log

node_modules
/node_modules
vendor/*
!vendor/keep-me
```

sorts to this:

```gitignore
# Build output
*.log
/target/

# Keep the checked-in log
!important.log

/node_modules
node_modules
vendor/*
!vendor/keep-me
```

Blank lines and comments are kept where they were, so the `--comment-prefix` flag is not accepted
with this sorting method. A `#` in the first column is already a comment in this format, and
comments never move.

A negation which was already doing nothing goes on doing nothing, since fixing it would mean
changing what the file ignores. Use `git check-ignore -v` to find out which pattern really decides
whether to ignore a given path.

With `--unique`, two lines count as the same pattern when git would read them the same way, so
`foo`, `**/foo`, `/**/foo`, and `foo` followed by a space are all one pattern. The copy that is kept
is the _last_ one. Keeping an earlier copy could change what the file ignores, since a later copy
may be overriding a negation between them.

Removing lines can change which lines may be sorted together. If the only negation between two runs
of patterns goes away, those runs become one block and are sorted together. And if the only pattern
before a blank line goes away, that blank line ends up at the top of the file. Neither of these
changes what the file ignores, but both show up in the diff.

This sorting method accepts the `--locale` and `--case-insensitive` flags. It does not accept the
`--windows` flag, since gitignore patterns always use `/` as the separator.

It does not accept the `--reverse` flag either. There's no meaningful way to reverse the sorting
order of a `.gitignore` file.

This sorting method can also be used for `.npmignore` and `.dockerignore` files, but those differ
from `.gitignore` files in some ways. Both npm and Docker trim the whitespace around a pattern
before they look for the `!`, and git does not. So a line that puts a space before the `!` is a
negation to npm and Docker. This method follows git, so it sorts that line in among the plain
patterns. This will move negations for those files, which could cause them to not be applied as
expected. If you want to use this sorting method for those files, make sure you don't have any
negation lines that start with whitespace.

Only use `--unique` on files that really do follow git's rules, such as `.npmignore`. A bare `foo`
in a `.dockerignore` file matches only at the top of the tree, so two lines that `omegasort` would
call one pattern can be two different patterns to Docker.

A line starting with a byte order mark stays where it is. Git skips one BOM at the very start of a
file, so `<BOM>!foo` is the negation `!foo` on the first line and a pattern for a file whose name
begins with a mark anywhere else. A mark at the start of the file is left at the front, in front of
whichever line ends up first. If a line carrying its own mark ends up first in a file that had none,
a mark is written in front of it, so that reading the file back does not take the line's mark for
the file's. Note that this case is somewhat pathological, since it doesn't make sense to use a BOM
byte in a regular ignore pattern most of the time!

### IP (`--sort ip`)

This method assumes that each line is an IPv4 or IPv6 address (not a network).

The sorting method is the same as if each line were the corresponding integer for the address. IPv4
addresses always sort before IPv6 addresses.

This sorting method accepts the `--reverse` flag.

### Network (`--sort network`)

This method assumes that each line is an IPv4 or IPv6 network in CIDR notation.

If there are two networks with the same base address they are sorted with the larger network first
(so 1.1.1.0/24 comes before 1.1.1.0/28). IPv4 networks always sort before IPv6 networks.

This sorting method accepts the `--reverse` flag.

<!-- /sorting-methods -->

## Linting and Tidying this Code

The code in this repo is linted and tidied with
[`precious`](https://github.com/houseabsolute/precious). This repo contains a `mise.toml` file.
[Mise](https://mise.jdx.dev/) is a tool for managing dev tools with per-repo configuration. You can
install `mise` and use it to run `precious` as follows:

```
# Installs mise
curl https://mise.run | sh
# Installs precious and other dev tools
mise install
```

Once this is done, you can run `precious` via `mise`:

```
# Lints all code
mise exec -- precious lint -a
# Tidies all code
mise exec -- precious tidy -a
```

If you want to use `mise` for other projects, see [its documentation](https://mise.jdx.dev/) for
more details on how you can configure your shell to always activate `mise`.
