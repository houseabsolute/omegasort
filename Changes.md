<!-- next-header -->

## NEXT - TBD

## 0.3.0 - 2026-12-06

- `--sort datetime-text` did not recognize a datetime when text came after it on the same line, so
  those lines were sorted as plain text. Now the datetime is parsed, and lines with the same
  datetime are sorted by the text after it.
- `--sort datetime-text` gave a date with no time the current time of day in the local time zone.
  This made two copies of the same date compare as unequal, so `--check --reverse` could reject a
  file with a repeated date. Now a date with no time is midnight UTC. A time with no date, or a year
  and month with no day, got today's date filled in, so the order could change from one day to the
  next. These are no longer treated as datetimes.
- `--sort numbered-text` did not sort lines by their text when they started with the same number
  written two ways, like `1` and `1.0`. Now it does. It also treated two numbers as the same when
  they differed only past about 16 digits, like `9007199254740992` and `9007199254740993`. Now the
  numbers are compared exactly.
- `--sort numbered-text` now handles negative numbers. A line that starts with a `-` and then a
  digit, like `-5 apples`, used to count as a line with no number, so it sorted as text after all
  the numbered lines. Now it sorts by its value, before zero and the positive numbers. This means
  `--check` can now fail on a file it used to accept.
- Lines that compare as equal but are not the same text, like `foo` and `Foo` with
  `--case-insensitive` and no `--locale`, were left in the order they had in the file. This made the
  output depend on the input order, and `--unique` could leave repeated lines behind. This also
  affected `--sort path`, `--sort ip`, `--sort network`, and the text after the number or datetime
  with `--sort numbered-text` and `--sort datetime-text`. Now these lines are sorted by their text.
  This means `--check` can now fail on a file it used to accept, such as one with `foo` before `Foo`
  when sorting case-insensitively.
- With `--comment-prefix`, a comment at the end of a file was deleted when the file was sorted. Now
  it stays at the end.
- With `--comment-prefix`, empty lines between two comment lines were deleted when the file was
  sorted, and `--check` rejected the file. Now the empty lines are kept as part of the comment.
- An empty `--comment-prefix` made every line a comment, so the file was never sorted, `--check`
  always passed, and `--stdout` printed nothing. Now an empty prefix is an error.
- A file that used a lone `\r` as its line ending was read as a single line, so it was never sorted
  and `--check` always passed. Now its lines are split on `\r`. The exception is `--sort gitignore`,
  which never reorders such a file, because git reads it as a single pattern.
- A file with `\n` line endings could be taken for one that uses a lone `\r`. This happened when the
  file had a stray `\r` in its first line and that line was longer than 2,048 bytes. Sorting it
  replaced every `\n` with a `\r`. Now a file is only treated as using a lone `\r` when it has no
  `\n` at all.
- `--sort ip` could not parse an IPv4-mapped IPv6 address like `::ffff:1.2.3.4`.
- Fixed several places where the docs did not match the code. The file argument is required, not
  optional. `--comment-prefix` ignores leading whitespace before the prefix. And `--check` also
  fails on duplicate lines with `--unique`, and on empty lines that are not followed by a comment.
  The `--sort datetime-text` docs also gave an example datetime with no time zone, which was not
  recognized.
- `--sort datetime-text` now uses [jiff](https://docs.rs/jiff) to parse datetimes, instead of
  `dateparser`, and the README lists the formats it recognizes. These are now recognized and were
  not before: a datetime with no offset, which is treated as UTC; a space instead of the `T` between
  the date and time; an offset with no colon, like `+0200`; a space before the offset, like
  `19:13:16 +0200`; a time zone name, like `[America/Chicago]`; ISO 8601 with no separators, like
  `20190827T191316Z` or `20190827`; a date with no zero padding, like `2019-8-27`; and RFC 2822
  datetimes, like `Tue, 27 Aug 2019 19:13:16 +0000`. Also, `2019-08-27T19` used to be treated as
  midnight, and now it is 19:00.

  Some formats are no longer recognized: plain numbers, which were taken as Unix timestamps; dates
  with the month first, like `8/27/2019`, where the parser had to guess whether the month or the day
  came first; dates with a month name, like `2019-Aug-27`; fractional seconds with more than 9
  digits; and datetimes after `9999-12-30T22:00:00Z`. A line that starts with one of these now sorts
  as a line without a datetime.

## 0.2.1 - 2026-09-07

- Upgraded all crate dependencies. This includes some upgrades flagged by `cargo-audit` for `anyhow`
  and `crossbeam-epoch`.

## 0.2.0 - 2026-09-07

- Added a new `gitignore` sorting method. Gitignore files are more complex than just a list of
  paths, and ordering in the file matters when it comes to things like lines with `!` prefixes. See
  the documentation for this sorting method for more details. Addresses GH #13.

  Using `--sort path` on a `.gitignore` file can silently change what that file ignores in some
  cases, because it moves negations without regard to the patterns they override. Use
  `--sort gitignore` for these files instead.

- Running `--check` with `--reverse` would incorrectly report a file as unsorted when it had two
  identical lines.
- A file with CRLF line endings could be rewritten to only use `\r` when its 2048th byte was the
  `\r` of a `\r\n`.
- `omegasort` would refuse to sort an empty file or a single-line file with no trailing line ending.
  Now it simply leaves such files as-is, since there's nothing to sort in these cases.
- A BOM at the start of a file is no longer treated as part of its first line. Previously, this
  would be treated as file content and could be sorted onto a different line. Now, the BOM is
  excluded from sorting and left in place.

## 0.1.3 - 2023-11-04

- When sorting a file with repeated lines with a `--locale`, the sorting order was not always
  consistent, and the `--unique` flag could leave duplicates behind.
- As of this release there are no longer binaries built for MIPS on Linux. These targets have been
  demoted to tier 3 support by the Rust compiler.

## 0.1.2 - 2023-06-04

- Sorting is now done in parallel using [rayon](https://docs.rs/rayon/latest/rayon/). This
  significantly speeds up sorting of large files. In my experiments, a c. 100MB file went from 12s
  to 8s. A c. 1GB file went from 2m40s to 1m40s.

## 0.1.1 - 2023-05-20

- Fixed the release orchestration so releases are only built with stable Rust.

## 0.1.0 - pulled

- I rewrote it in Rust (RIIR).
- Added the ability to preserve comments in files when sorting. Use the `--comment-prefix` option
  for this.
- Fixed the handling of empty lines when running in `--check` mode. Fixes GH #3.

## 0.0.7 - 2022-11-12

- Added Darwin arm64 and Windows arm64 builds.

## 0.0.6 - 2022-11-06

- When a file is already sorted, `omegasort` will no longer write to the file. This means that the
  file's last modification time will not change in this case. Fixes #3.

## 0.0.5 - 2021-03-27

- Added a `--unique` flag. This can also be used with `--check` to check that a file is both sorted
  and unique.
- Always close temp files before moving them. On Windows attempting to move an open file causes an
  error.

## 0.0.4 - 2020-12-29

- Fix handling of errors during initialization. These sorts of error could lead to a confusing panic
  instead of showing the actual error message.
- Handle the case where stdout is not connected to the terminal. Previously this caused an error
  during initialization.
- Replace file renaming with copying to handle the case where the temp file we sort into and the
  original file are not on the same partition.
- Fix bug where sorting wasn't stable in the presence of two case-insensitively identical lines (and
  possibly other similar scenarios).

## 0.0.3 - 2020-12-27

- Fix terminal width check. It was using the height as the width. In addition, it now makes the text
  width 90 characters if the terminal is wider than that.

## 0.0.2 - 2019-09-27

- The `--check` flag was not implemented and now it is.

## 0.0.1 - 2019-08-27

- First release upon an unsuspecting world.
