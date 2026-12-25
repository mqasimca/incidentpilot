use clap::{Parser, Subcommand, ValueEnum};
use incidentpilot::{benchmark, collect, evaluate, investigate, mcp, model, report};
use std::{
    fs::File,
    io::Read,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
    Html,
}

#[derive(Parser)]
#[command(
    version,
    about,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
struct Args {
    #[command(subcommand)]
    command: Option<Action>,
    /// Local JSON telemetry snapshot
    #[arg(required = true)]
    snapshot: Option<PathBuf>,
    #[arg(short, long, value_enum, default_value = "text")]
    format: Format,
    /// Optional model name or local server alias
    #[arg(long)]
    model: Option<String>,
    #[arg(long, value_enum, requires = "model")]
    provider: Option<model::Provider>,
    /// Explicitly allow sending normalized signals and relative times to the selected hosted provider
    #[arg(long, requires = "provider")]
    allow_remote: bool,
    /// Local model port on 127.0.0.1
    #[arg(long, requires = "model")]
    port: Option<u16>,
}

#[derive(Subcommand)]
enum Action {
    /// Serve one read-only investigation tool over MCP stdio
    Mcp,
    /// Score exact hypotheses and evidence on the built-in synthetic cases
    Eval,
    /// Diagnose eight blinded lab cases and score decisions and citations
    Bench(benchmark::Options),
    /// Verify saved benchmark reports and compare them as Markdown
    Compare {
        #[arg(required = true)]
        reports: Vec<PathBuf>,
    },
    /// Emit a snapshot from loopback Prometheus and optionally kubectl proxy
    Collect {
        #[arg(long)]
        service: String,
        #[arg(long)]
        namespace: String,
        #[arg(long, default_value_t = 9090)]
        prometheus_port: u16,
        #[arg(long)]
        kube_port: Option<u16>,
        /// End of the ten-minute sample window in Unix seconds (defaults to now)
        #[arg(long)]
        end: Option<i64>,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    match args.command {
        Some(Action::Mcp) => return Ok(mcp::serve()?),
        Some(Action::Compare { reports }) => {
            print!("{}", benchmark::compare(&reports)?);
            return Ok(());
        }
        Some(Action::Bench(options)) => {
            let result = benchmark::run(&options)?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            if result["invalid_responses"] != 0 {
                return Err("invalid benchmark responses".into());
            }
            return Ok(());
        }
        Some(Action::Eval) => {
            let score = evaluate::run()?;
            println!("{}", serde_json::to_string_pretty(&score)?);
            if score["passed"] != score["total"] {
                return Err("evaluation failed".into());
            }
            return Ok(());
        }
        Some(Action::Collect {
            service,
            namespace,
            prometheus_port,
            kube_port,
            end,
        }) => {
            let end = end.unwrap_or(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64);
            let snapshot = collect::snapshot(service, &namespace, prometheus_port, kube_port, end)?;
            println!("{}", serde_json::to_string_pretty(&snapshot)?);
            return Ok(());
        }
        None => {}
    }
    let provider = args.provider.unwrap_or(model::Provider::Local);
    if !matches!(provider, model::Provider::Local) && (!args.allow_remote || args.port.is_some()) {
        return Err("hosted review requires --allow-remote and no --port".into());
    }
    let mut bytes = vec![];
    const MAX: u64 = 2 * 1024 * 1024;
    File::open(args.snapshot.ok_or("snapshot required")?)?
        .take(MAX + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX {
        return Err("snapshot exceeds 2 MiB".into());
    }
    let mut result = investigate(serde_json::from_slice(&bytes)?)?;
    if let Some(name) = args.model
        && !result.hypotheses.is_empty()
    {
        result.review = Some(model::request(
            &result,
            &name,
            args.port.unwrap_or(8080),
            provider,
        )?);
    }
    println!(
        "{}",
        match args.format {
            Format::Text => report::text(&result),
            Format::Json => serde_json::to_string_pretty(&result)?,
            Format::Html => report::html(&result),
        }
    );
    Ok(())
}
