use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use orven_cli::config::Config;
use orven_cli::diagnostic::CliError;
use orven_cli::license::license_inventory;
use orven_cli::provenance::build_provenance;
use orven_core::ErrorKind;
use orven_core::capability::compiled_capabilities;
use orven_core::storage_candidate::StorageCandidateCapabilities;
use serde_json::{Value, json};

#[derive(Parser)]
#[command(
    name = "orvendb",
    version,
    about = "OrvenDB local engine, configuration, and storage inspection tools"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    Local(orven_cli::local::LocalArgs),
    Version,
    Capabilities,
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    Licenses {
        #[arg(long, default_value = "Cargo.toml")]
        manifest_path: PathBuf,
    },
    StorageRequirements,
    Storage {
        #[command(subcommand)]
        command: StorageCommand,
    },
}

#[derive(Subcommand)]
enum StorageCommand {
    Inspect(orven_cli::storage::InspectionArguments),
}

#[derive(Subcommand)]
enum ConfigCommand {
    Check {
        #[arg(long)]
        file: Option<PathBuf>,
    },
}

fn run(cli: Cli) -> Result<Value, CliError> {
    match cli.command.unwrap_or(Command::Version) {
        Command::Local(arguments) => orven_cli::local::run(arguments).map_err(CliError::Local),
        Command::Storage {
            command: StorageCommand::Inspect(arguments),
        } => orven_cli::storage::inspect(arguments),
        Command::Version => serde_json::to_value(build_provenance()).map_err(|_| CliError::Output),
        Command::Capabilities => {
            let capabilities = compiled_capabilities();
            Ok(json!({
                "release_channel": "development",
                "orvenql":orven_query::language_capabilities(),
                "database_operations_available": true,
                "database_operation_scope": "offline_local",
                "local_embedded_operations_available": true,
                "local_index_operations_available": true,
                "index_build_mode": "bounded_atomic_transaction",
                "isolation_contracts": {
                    "snapshot": orven_tx::IsolationMode::Snapshot.contract(),
                    "validated": orven_tx::IsolationMode::Validated.contract()
                },
                "core": capabilities.iter().map(|capability| json!({ "name": capability.name, "status": capability.status.as_str() })).collect::<Vec<_>>(),
                "tools": ["version", "config_check", "license_inventory", "storage_requirements","storage_inspect","local_embedded"]
            }))
        }
        Command::Config {
            command: ConfigCommand::Check { file },
        } => {
            let mut config = match file {
                Some(path) if path.as_os_str() == "-" => Config::read(io::stdin().lock())?,
                Some(path) => Config::from_path(&path)?,
                None => Config::default(),
            };
            config.apply_environment(std::env::vars_os())?;
            let config = config.validate()?;
            let limits = config.budget_limits();
            let storage = config.storage_config();
            Ok(json!({
                "valid": true,
                "request_timeout_ms": config.request_timeout().as_millis(),
                "storage": {
                    "page_size_candidate_bytes": storage.page_size_candidate().bytes(),
                    "page_cache_bytes": storage.cache_budget_bytes(),
                    "requested_durability": storage.durability().as_str()
                },
                "budgets": {
                    "storage_bytes": limits.storage_bytes,
                    "memory_bytes": limits.memory_bytes,
                    "execution_units": limits.execution_units,
                    "branches": limits.branches,
                    "transactions": limits.transactions
                }
            }))
        }
        Command::Licenses { manifest_path } => {
            serde_json::to_value(license_inventory(&manifest_path)?).map_err(|_| CliError::Output)
        }
        Command::StorageRequirements => {
            let unmet = StorageCandidateCapabilities::unverified().unmet_requirements();
            Ok(json!({
                "candidate_selected": false,
                "requirements": unmet.into_iter().map(|requirement| json!({"requirement": format!("{requirement:?}"), "evidence": "unverified"})).collect::<Vec<_>>()
            }))
        }
    }
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            if matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) {
                return if error.print().is_ok() {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                };
            }
            if writeln!(
                io::stderr().lock(),
                "invalid_input: invalid command-line arguments; use --help"
            )
            .is_err()
            {
                return ExitCode::FAILURE;
            }
            return ExitCode::from(2);
        }
    };
    let inspection_requested = matches!(&cli.command, Some(Command::Local(arguments)) if arguments.is_check())
        || matches!(
            &cli.command,
            Some(Command::Storage {
                command: StorageCommand::Inspect(_)
            })
        );
    let result = run(cli).and_then(|output| {
        let exit_code = if output.get("success").and_then(Value::as_bool) == Some(false)
            || (inspection_requested && output.get("clean").and_then(Value::as_bool) != Some(true))
        {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
        let mut stdout = io::stdout().lock();
        serde_json::to_writer_pretty(&mut stdout, &output).map_err(|_| CliError::Output)?;
        writeln!(stdout).map_err(|_| CliError::Output)?;
        Ok(exit_code)
    });
    match result {
        Ok(exit_code) => exit_code,
        Err(error) => {
            if writeln!(io::stderr().lock(), "{}: {error}", error.kind().code()).is_err() {
                return ExitCode::FAILURE;
            }
            if error.kind() == ErrorKind::InvalidInput {
                ExitCode::from(2)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
