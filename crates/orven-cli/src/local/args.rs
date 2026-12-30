use clap::{Args, Subcommand};
use std::path::PathBuf;

#[derive(Args)]
#[command(
    about = "Exercise the embedded engine on a local store",
    long_about = "Exercise the embedded engine on a local store. Commands open and recover the store, then close it. Names are case-sensitive. Scope paths accept namespace/database/branch/collection; the namespace defaults to dev. Every invocation must select the same --data-dir. This is an offline development tool."
)]
pub struct LocalArgs {
    #[arg(
        long,
        global = true,
        default_value = "./data",
        help = "Local workspace directory; init creates it privately, with storage in engine/"
    )]
    pub data_dir: PathBuf,
    #[command(subcommand)]
    pub command: LocalCommand,
}
impl LocalArgs {
    pub fn is_check(&self) -> bool {
        matches!(self.command, LocalCommand::Check)
    }
}
#[derive(Subcommand)]
pub enum LocalCommand {
    #[command(about = "Create a new store and the dev namespace; refuses an existing store")]
    Init,
    #[command(about = "Inspect the selected store identity, geometry, and allocation watermark")]
    Info,
    #[command(about = "Validate stored page frames and recover every database catalog")]
    Check,
    #[command(about = "Persist a checkpoint for every database catalog")]
    Checkpoint,
    #[command(about = "Create and list namespaces")]
    Namespace {
        #[command(subcommand)]
        command: NamespaceCommand,
    },
    #[command(about = "Create and list databases in a namespace")]
    Database {
        #[command(subcommand)]
        command: DatabaseCommand,
    },
    #[command(about = "Create and list collections on a branch")]
    Collection {
        #[command(subcommand)]
        command: CollectionCommand,
    },
    #[command(about = "Fork persistent branches and list database branches")]
    Branch {
        #[command(subcommand)]
        command: BranchCommand,
    },
}
#[derive(Subcommand)]
pub enum NamespaceCommand {
    Create { name: String },
    List,
}
#[derive(Subcommand)]
pub enum DatabaseCommand {
    Create {
        #[arg(help = "namespace/database or database in dev")]
        path: String,
    },
    List {
        #[arg(default_value = "dev")]
        namespace: String,
    },
}
#[derive(Subcommand)]
pub enum CollectionCommand {
    Create {
        #[arg(help = "[namespace/]database/branch/collection")]
        path: String,
    },
    List {
        #[arg(help = "[namespace/]database/branch")]
        path: String,
    },
}
#[derive(Subcommand)]
pub enum BranchCommand {
    Fork {
        #[arg(help = "[namespace/]database/source-branch")]
        path: String,
        name: String,
    },
    List {
        #[arg(help = "[namespace/]database")]
        path: String,
    },
}
