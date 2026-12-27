# bestow

A symlink farm manager, similar to GNU Stow. Works on Windows, macOS, and Linux.

bestow helps you manage dotfiles and software packages by creating symlinks in a target directory that point back into a stow directory. This lets you keep your configuration files organized in one place while making them appear in the locations your tools expect.

## Why bestow?

GNU Stow is a popular tool for managing symlink farms, but it only runs on Unix-like systems. bestow brings the same workflow to Windows users, while also working on macOS and Linux as a drop-in alternative.

## Install

```
cargo install --git https://github.com/mjukvara/bestow
```

## Usage

```
bestow [OPTIONS] <PACKAGE>...
```

Packages are subdirectories inside the stow directory. By default, bestow stows packages (creates symlinks). Use `-D` to delete and `-R` to restow.

### Options

| Flag | Description |
|------|-------------|
| `-t`, `--target <DIR>` | Target directory where symlinks are created (default: parent of stow dir) |
| `-d`, `--dir <DIR>` | Stow directory containing packages (default: current directory) |
| `-S`, `--stow` | Stow packages (default action) |
| `-D`, `--delete` | Unstow/delete packages |
| `-R`, `--restow` | Restow packages (unstow then stow) |
| `-n`, `--no` | Dry run: simulate without making changes |
| `--adopt` | Move existing target files into the package before stowing |
| `--ignore <REGEX>` | Ignore files at paths matching REGEX (can be repeated) |
| `--defer <REGEX>` | Skip conflicts at paths matching REGEX |
| `--override <REGEX>` | Replace links at paths matching REGEX that other packages own |
| `-v`, `--verbose` | Verbose output (repeat for more: `-vv`) |

`--ignore`, `--defer` and `--override` match either the path relative to the target directory, such as `bin/tool`, or the file name alone. That is also the path from the top of the package. It has `/` between its parts on Windows too.

An ignored file gets no link of its own, but when bestow links the directory it is in as a whole, it can still be reached through that link.

Like GNU Stow, bestow does not link files about the package itself: `.gitignore`, `COPYING`, and names that start with `README` or `LICENSE`, at the top of a package. Further down in a package, bestow does link them, including `.gitignore`, which GNU Stow skips everywhere. `-D` and `-R` remove links to the skipped files, whether an earlier version or you made them.

### Example

Stow a `dotfiles` package from `~/stow` into `~`:

```
bestow -d ~/stow -t ~ dotfiles
```

## License

GPL-3.0
