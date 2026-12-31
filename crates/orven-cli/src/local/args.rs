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
    #[command(about = "Plan, apply or resume ordered offline OrvenQL migrations")]
    Migrate {
        #[command(subcommand)]
        command: MigrateCommand,
    },
    #[command(about = "Execute a bounded UTF-8 OrvenQL file offline; use --file - for stdin")]
    Query(QueryArgs),
    #[command(about = "Build, inspect, scan, and verify branch-local transactional indexes")]
    Index {
        #[command(subcommand)]
        command: IndexCommand,
    },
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
    #[command(about = "Read and mutate documents; body limits are 1 MiB and 8192 values")]
    Document {
        #[command(subcommand)]
        command: DocumentCommand,
    },
}
#[derive(Subcommand)]
pub enum IndexCommand {
    #[command(
        about = "Atomically build a bounded index; missing sorts before null before typed values in ascending order; sparse omits absent fields and includes null"
    )]
    Create {
        path: String,
        name: String,
        #[arg(
            long = "field",
            required = true,
            help = "Repeat path:type:asc or path:type:desc; nested object paths use dots"
        )]
        fields: Vec<String>,
        #[arg(long)]
        unique: bool,
        #[arg(long)]
        sparse: bool,
    },
    List {
        path: String,
    },
    Drop {
        path: String,
        name: String,
        #[arg(long)]
        if_generation: Option<String>,
    },
    Rebuild {
        path: String,
        name: String,
        #[arg(long)]
        if_generation: Option<String>,
    },
    #[command(
        about = "Scan a pinned index; JSON arrays select leading fields, bounds select the following field; use the Rust cursor API for pagination"
    )]
    Scan {
        path: String,
        name: String,
        #[arg(long, conflicts_with_all = ["prefix_json", "lower_json", "upper_json"])]
        equals_json: Option<String>,
        #[arg(long)]
        prefix_json: Option<String>,
        #[arg(long)]
        lower_json: Option<String>,
        #[arg(long)]
        upper_json: Option<String>,
        #[arg(long, requires = "lower_json")]
        exclude_lower: bool,
        #[arg(long, requires = "upper_json")]
        exclude_upper: bool,
        #[arg(long, default_value_t = 128)]
        limit: usize,
        #[arg(long)]
        if_generation: Option<String>,
    },
    #[command(
        about = "Compare index entries and typed documents in both directions at a pinned branch root"
    )]
    Verify {
        path: String,
        name: Option<String>,
        #[arg(long, default_value_t = 100000)]
        maximum_records: u64,
    },
    Stats {
        path: String,
        name: String,
        #[arg(long, default_value_t = 100000)]
        maximum_entries: u64,
        #[arg(
            long,
            help = "Compare physical page sharing against this branch in the same database"
        )]
        reference_branch: Option<String>,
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
#[derive(Args)]
#[group(required = true, multiple = false)]
pub struct JsonInput {
    #[arg(
        long,
        help = "JSON object with 64-bit integers/floats; prefer --file for shell-independent input"
    )]
    pub json: Option<String>,
    #[arg(long, help = "Read a JSON object from a UTF-8 file, or - for stdin")]
    pub file: Option<PathBuf>,
}
#[derive(Args)]
pub struct WriteInput {
    #[command(flatten)]
    pub input: JsonInput,
    #[arg(
        long,
        help = "Input is an OrvenDB typed JSON object with type/value tags"
    )]
    pub typed: bool,
}
#[derive(Subcommand)]
pub enum DocumentCommand {
    Create {
        path: String,
        #[arg(long, help = "Immutable record ID; generated if omitted")]
        id: Option<String>,
        #[command(flatten)]
        input: WriteInput,
    },
    Read {
        path: String,
        id: String,
        #[arg(long, help = "Return type/value tags for every value")]
        typed: bool,
    },
    Replace {
        path: String,
        id: String,
        #[command(flatten)]
        input: WriteInput,
        #[arg(long, help = "Apply only if the document still has this revision")]
        if_revision: Option<String>,
    },
    #[command(
        alias = "update",
        about = "Set supplied top-level fields atomically; omitted fields remain unchanged, null is a value"
    )]
    Patch {
        path: String,
        id: String,
        #[command(flatten)]
        input: WriteInput,
        #[arg(long, help = "Apply only if the document still has this revision")]
        if_revision: Option<String>,
    },
    Delete {
        path: String,
        id: String,
        #[arg(long, help = "Apply only if the document still has this revision")]
        if_revision: Option<String>,
    },
    #[command(about = "Read revision/schema metadata, including a deleted record's tombstone")]
    Revision { path: String, id: String },
}

#[derive(Args)]
pub struct QueryArgs {
    #[arg(
        long,
        help = "Validate syntax, bindings, catalog types and capabilities without executing"
    )]
    pub check: bool,
    #[arg(long)]
    pub file: PathBuf,
    #[arg(long)]
    pub namespace: Option<String>,
    #[arg(long)]
    pub database: Option<String>,
    #[arg(long, help = "Separate plain JSON object of named parameter values")]
    pub params_file: Option<PathBuf>,
}

#[derive(Subcommand)]
pub enum MigrateCommand {
    Plan(MigrateArgs),
    Apply(MigrateArgs),
    Resume(MigrateArgs),
}
#[derive(Args)]
pub struct MigrateArgs {
    #[arg(long)]
    pub dir: PathBuf,
    #[arg(long)]
    pub namespace: String,
    #[arg(long)]
    pub database: String,
    #[arg(long, default_value = "main")]
    pub branch: String,
}
