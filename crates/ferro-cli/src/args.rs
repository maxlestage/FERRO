//! The commands and their options.

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "ferro",
    about = "FERRO — the Rust-native package manager. Forge your environment.",
    disable_version_flag = true,
    arg_required_else_help = true,
    propagate_version = false
)]
pub struct Cli {
    /// Only show errors
    #[arg(short, long, global = true, conflicts_with = "verbose")]
    pub quiet: bool,
    /// Show what FERRO does, step by step
    #[arg(short, long, global = true)]
    pub verbose: bool,
    /// Print the result as JSON
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Install packages
    #[command(arg_required_else_help = true)]
    Install {
        /// Packages (`ripgrep`, `node@22`, `community/git`) or formula files (`./tool.toml`)
        #[arg(required = true)]
        packages: Vec<String>,
        /// Install again what is installed; replace files FERRO does not know
        #[arg(long)]
        force: bool,
        /// Install without the dependencies, and report the missing ones
        #[arg(long)]
        no_dependencies: bool,
        /// Show what would be installed, and change nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove installed packages
    #[command(arg_required_else_help = true)]
    Uninstall {
        #[arg(required = true)]
        packages: Vec<String>,
        /// Remove even when other packages need it
        #[arg(long)]
        force: bool,
    },
    /// List the installed packages
    List {
        /// Show the versions
        #[arg(long)]
        versions: bool,
        /// Show what each package needs, and which were installed as dependencies
        #[arg(long)]
        dependencies: bool,
    },
    /// Show what is known about a package
    Info {
        /// A package (`ripgrep`) or a formula file (`./tool.toml`)
        package: String,
    },
    /// Show the history of operations
    History {
        /// How many operations to show
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Check that the installation is healthy
    Doctor,
    /// Read and change the settings
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Show the version of FERRO
    Version,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Show every setting
    List,
    /// Show one setting
    Get { key: String },
    /// Change a setting
    Set { key: String, value: String },
    /// Put every setting back to its default
    Reset,
    /// Show where the configuration file is
    Path,
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn commands_and_options_are_parsed() {
        let cli =
            Cli::try_parse_from(["ferro", "install", "git", "ripgrep", "--dry-run", "--json"])
                .unwrap();
        assert!(cli.json && !cli.quiet);
        match cli.command {
            Command::Install {
                packages,
                dry_run,
                force,
                ..
            } => {
                assert_eq!(packages, ["git", "ripgrep"]);
                assert!(dry_run && !force);
            }
            other => panic!("{other:?}"),
        }
        assert!(Cli::try_parse_from(["ferro", "install"]).is_err());
        assert!(Cli::try_parse_from(["ferro", "--quiet", "--verbose", "list"]).is_err());
        assert!(Cli::try_parse_from(["ferro", "frobnicate"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["ferro", "config", "set", "ui.color", "never"])
                .unwrap()
                .command,
            Command::Config {
                command: ConfigCommand::Set { .. }
            }
        ));
    }
}
