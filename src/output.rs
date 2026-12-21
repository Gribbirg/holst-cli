use std::io::Write;

use crate::error::AppError;

#[derive(serde::Serialize)]
#[serde(untagged)]
pub(crate) enum Report {
    Info {
        name: &'static str,
        version: &'static str,
        dry_run: bool,
    },
}

impl Report {
    pub fn info(dry_run: bool) -> Self {
        Self::Info {
            name: "holst",
            version: env!("CARGO_PKG_VERSION"),
            dry_run,
        }
    }

    pub fn write(self, mut writer: impl Write, json: bool) -> Result<(), AppError> {
        if json {
            serde_json::to_writer(&mut writer, &self)?;
            writeln!(writer)?;
        } else {
            let (text, dry_run) = match self {
                Self::Info {
                    name,
                    version,
                    dry_run,
                } => (format!("{name} {version}"), dry_run),
            };
            let prefix = if dry_run { "[dry-run] " } else { "" };
            writeln!(writer, "{prefix}{text}")?;
        }
        writer.flush()?;
        Ok(())
    }
}
