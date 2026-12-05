use cellscript_artifact_checker::{check_bundle, read_bounded_input, CheckerBudgets};
use clap::Parser;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "cellscript-artifact-checker")]
#[command(about = "Bounded independent CellScript lowering-record and CKB ELF checker")]
struct Args {
    #[arg(long)]
    artifact: PathBuf,
    #[arg(long)]
    metadata: PathBuf,
    #[arg(long = "lowering-record")]
    lowering_record: PathBuf,
    #[arg(long = "source-map")]
    source_map: PathBuf,
    #[arg(long)]
    policy: Option<PathBuf>,
}

fn main() {
    let args = Args::parse();
    match run(args) {
        Ok(report) => match serde_json::to_string(&report) {
            Ok(json) => println!("{json}"),
            Err(error) => {
                eprintln!("V2401: failed to serialize checker report: {error}");
                std::process::exit(2);
            }
        },
        Err(error) => {
            let json = serde_json::to_string(&error)
                .unwrap_or_else(|_| format!(r#"{{"code":"{}","message":"checker rejection"}}"#, error.code.as_str()));
            eprintln!("{json}");
            std::process::exit(1);
        }
    }
}

fn run(args: Args) -> Result<cellscript_artifact_checker::CheckerReport, cellscript_artifact_checker::CheckerError> {
    const MAX_POLICY_BYTES: u64 = 16 * 1024;
    let budgets = match args.policy {
        Some(path) => {
            let bytes = read_bounded_input(&path, "checker policy", MAX_POLICY_BYTES)?;
            serde_json::from_slice::<CheckerBudgets>(&bytes).map_err(|error| cellscript_artifact_checker::CheckerError {
                code: cellscript_artifact_checker::CheckerRejectionCode::V2401MalformedJson,
                message: format!("failed to parse checker policy '{}': {error}", path.display()),
            })?
        }
        None => CheckerBudgets::default(),
    };
    let artifact = read_bounded_input(&args.artifact, "artifact", budgets.artifact_bytes)?;
    let metadata = read_bounded_input(&args.metadata, "metadata", budgets.record_bytes)?;
    let record = read_bounded_input(&args.lowering_record, "lowering record", budgets.record_bytes)?;
    let source_map = read_bounded_input(&args.source_map, "source map", budgets.source_map_bytes)?;
    check_bundle(&artifact, &metadata, &record, &source_map, &budgets)
}
