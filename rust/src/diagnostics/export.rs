use super::{Filter, Format, Log};
use anyhow::{Context, Result, ensure};
use std::{
    io::{BufWriter, Write},
    path::Path,
};
use tempfile::NamedTempFile;

fn csv(value: &str) -> String {
    let prefix = if value.trim_start().starts_with(['=', '+', '-', '@'])
        || value.starts_with(['\t', '\r', '\n'])
    {
        "'"
    } else {
        ""
    };
    format!("\"{prefix}{}\"", value.replace('"', "\"\""))
}

impl Log {
    pub fn export(&self, path: &Path) -> Result<()> {
        self.export_filtered(path, &Filter::default())?;
        Ok(())
    }
    pub fn export_filtered(&self, path: &Path, filter: &Filter) -> Result<usize> {
        filter.validate()?;
        ensure!(!path.try_exists()?, "Choose an unused diagnostic file name");
        let format = match path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "json" => Format::Json,
            "csv" => Format::Csv,
            "txt" | "log" => Format::Txt,
            "" => self.settings.export_format,
            _ => anyhow::bail!("Choose JSON, CSV or plain text"),
        };
        let mut file = NamedTempFile::new_in(path.parent().context("Choose an export directory")?)?;
        let mut out = BufWriter::new(file.as_file_mut());
        let rows = self
            .entries
            .iter()
            .filter(|e| filter.matches(e))
            .collect::<Vec<_>>();
        match format {
            Format::Json => serde_json::to_writer_pretty(&mut out, &rows)?,
            Format::Csv => {
                writeln!(out, "Time,Level,Instance,Category,Message,Source,Details\r")?;
                for e in &rows {
                    writeln!(
                        out,
                        "{},{},{},{},{},{},{}\r",
                        csv(&e.at),
                        csv(e.level.name()),
                        csv(&e.instance),
                        csv(&e.category),
                        csv(&e.text),
                        csv(e.details.source.as_deref().unwrap_or_default()),
                        csv(&e
                            .details
                            .data
                            .as_ref()
                            .map(ToString::to_string)
                            .unwrap_or_default())
                    )?;
                }
            }
            Format::Txt => {
                for e in &rows {
                    writeln!(
                        out,
                        "{} [{}] {} {} {}",
                        e.at,
                        e.level.name().to_uppercase(),
                        e.instance,
                        e.category,
                        e.text
                    )?;
                    if let Some(source) = &e.details.source {
                        writeln!(out, "  Source  {source}")?;
                    }
                    if let Some(data) = &e.details.data {
                        writeln!(out, "  Details  {data}")?;
                    }
                }
            }
        }
        out.flush()?;
        drop(out);
        file.as_file().sync_all()?;
        file.persist_noclobber(path).map_err(|e| e.error)?;
        Ok(rows.len())
    }
}
