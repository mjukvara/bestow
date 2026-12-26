use clap::Parser;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "bestow",
    version,
    about = "A symlink manager",
    long_about = "bestow manages symlink farms to install/uninstall packages (directories of files) \
                  into a target directory. bestow is based on GNU Stow.",
    arg_required_else_help = true
)]
pub struct Cli {
    /// Target directory where symlinks are created [default: parent of stow dir]
    #[arg(short, long, value_name = "DIR")]
    pub target: Option<PathBuf>,

    /// Stow directory containing packages [default: current directory]
    #[arg(short = 'd', long = "dir", value_name = "DIR")]
    pub stow_dir: Option<PathBuf>,

    /// Stow packages (default action)
    #[arg(short = 'S', long = "stow", group = "action")]
    pub stow: bool,

    /// Unstow/delete packages
    #[arg(short = 'D', long = "delete", group = "action")]
    pub delete: bool,

    /// Restow packages (unstow then stow)
    #[arg(short = 'R', long = "restow", group = "action")]
    pub restow: bool,

    /// Dry run: simulate without making changes
    #[arg(short = 'n', long = "no")]
    pub dry_run: bool,

    /// Move existing target files into the package before stowing
    #[arg(long)]
    pub adopt: bool,

    /// Ignore files matching REGEX pattern (can be repeated)
    #[arg(long, value_name = "REGEX", action = clap::ArgAction::Append)]
    pub ignore: Vec<String>,

    /// Skip conflicts with already-stowed packages matching REGEX
    #[arg(long, value_name = "REGEX", action = clap::ArgAction::Append)]
    pub defer: Vec<String>,

    /// Replace links at paths matching REGEX that other packages own
    #[arg(long, value_name = "REGEX", action = clap::ArgAction::Append)]
    pub override_: Vec<String>,

    /// Verbose output (repeat for more: -vv)
    #[arg(short, long, action = clap::ArgAction::Count)]
    pub verbose: u8,

    /// Packages to operate on
    #[arg(required = true, value_name = "PACKAGE")]
    pub packages: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use clap::error::ErrorKind;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("bestow").chain(args.iter().copied()))
            .expect("arguments should parse")
    }

    fn parse_err(args: &[&str]) -> ErrorKind {
        Cli::try_parse_from(std::iter::once("bestow").chain(args.iter().copied()))
            .expect_err("arguments should be rejected")
            .kind()
    }

    #[test]
    fn command_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn packages_only_uses_defaults() {
        let cli = parse(&["vim", "zsh"]);
        assert_eq!(cli.packages, ["vim", "zsh"]);
        assert_eq!(cli.target, None);
        assert_eq!(cli.stow_dir, None);
        assert!(!cli.stow && !cli.delete && !cli.restow);
        assert!(!cli.dry_run && !cli.adopt);
        assert!(cli.ignore.is_empty() && cli.defer.is_empty() && cli.override_.is_empty());
        assert_eq!(cli.verbose, 0);
    }

    #[test]
    fn short_flags() {
        let cli = parse(&["-t", "/tgt", "-d", "/dots", "-n", "-vv", "pkg"]);
        assert_eq!(cli.target, Some(PathBuf::from("/tgt")));
        assert_eq!(cli.stow_dir, Some(PathBuf::from("/dots")));
        assert!(cli.dry_run);
        assert_eq!(cli.verbose, 2);
        assert_eq!(cli.packages, ["pkg"]);
    }

    #[test]
    fn long_flags() {
        let cli = parse(&[
            "--target=/tgt",
            "--dir",
            "/dots",
            "--no",
            "--adopt",
            "--verbose",
            "pkg",
        ]);
        assert_eq!(cli.target, Some(PathBuf::from("/tgt")));
        assert_eq!(cli.stow_dir, Some(PathBuf::from("/dots")));
        assert!(cli.dry_run && cli.adopt);
        assert_eq!(cli.verbose, 1);
    }

    #[test]
    fn each_action_sets_only_its_flag() {
        for (short, long, expected) in [
            ("-S", "--stow", (true, false, false)),
            ("-D", "--delete", (false, true, false)),
            ("-R", "--restow", (false, false, true)),
        ] {
            for flag in [short, long] {
                let cli = parse(&[flag, "pkg"]);
                assert_eq!((cli.stow, cli.delete, cli.restow), expected, "{flag}");
            }
        }
    }

    #[test]
    fn different_actions_conflict() {
        for flags in [["-S", "-D"], ["-S", "-R"], ["-D", "-R"]] {
            let [first, second] = flags;
            for args in [[first, "p", second, "q"], [second, "p", first, "q"]] {
                assert_eq!(parse_err(&args), ErrorKind::ArgumentConflict, "{args:?}");
            }
        }
    }

    #[test]
    fn patterns_can_be_repeated() {
        let cli = parse(&[
            "--ignore",
            r"\.git",
            "--ignore=README.*",
            "--defer",
            "^bin",
            "--override",
            "^lib",
            "--override",
            "^etc",
            "pkg",
        ]);
        assert_eq!(cli.ignore, [r"\.git", "README.*"]);
        assert_eq!(cli.defer, ["^bin"]);
        assert_eq!(cli.override_, ["^lib", "^etc"]);
    }

    #[test]
    fn packages_are_required() {
        assert_eq!(parse_err(&["-n"]), ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn no_arguments_shows_help() {
        assert_eq!(
            parse_err(&[]),
            ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
        );
    }

    #[test]
    fn unknown_flag_is_rejected() {
        assert_eq!(parse_err(&["--bogus", "pkg"]), ErrorKind::UnknownArgument);
    }
}
