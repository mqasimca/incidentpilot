use clap::{Parser, ValueEnum};
use incidentpilot::{investigate, model, report};
use std::{fs::File, io::Read, path::PathBuf};

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
    Html,
}

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Local JSON telemetry snapshot
    snapshot: PathBuf,
    #[arg(short, long, value_enum, default_value = "text")]
    format: Format,
    /// Ask a loopback chat server to prioritize a supported hypothesis
    #[arg(long)]
    model: Option<String>,
    /// Local model port on 127.0.0.1
    #[arg(long, requires = "model")]
    port: Option<u16>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let mut bytes = vec![];
    const MAX: u64 = 2 * 1024 * 1024;
    File::open(args.snapshot)?
        .take(MAX + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX {
        return Err("snapshot exceeds 2 MiB".into());
    }
    let mut result = investigate(serde_json::from_slice(&bytes)?)?;
    if let Some(name) = args.model
        && !result.hypotheses.is_empty()
    {
        result.review = Some(model::request(&result, &name, args.port.unwrap_or(8080))?);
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
