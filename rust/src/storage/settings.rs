//! Parse and fingerprint the same bounded file contents. A settings review can
//! outlive the on-disk revision, including a missing file becoming present.
use super::*;

pub(crate) struct Settings<'p> {
    path: &'p Path,
    raw: Option<Vec<u8>>,
}

impl<'p> Settings<'p> {
    pub fn open(path: &'p Path) -> Result<Self> {
        let raw = match optional_meta(path)? {
            None => None,
            Some(meta) if meta.is_file() => Some(bytes(path, JSON_LIMIT)?),
            Some(_) => bail!("Expected a file at {}", path.display()),
        };
        Ok(Self { path, raw })
    }

    pub fn stamp(&self) -> Option<String> {
        self.raw
            .as_ref()
            .map(|data| hex::encode(Sha256::digest(data)))
    }

    fn parse<T: DeserializeOwned + Default>(&self) -> serde_json::Result<T> {
        match self.raw.as_deref() {
            None => Ok(T::default()),
            Some(data) => {
                serde_json::from_slice(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data))
            }
        }
    }

    pub fn read<T: DeserializeOwned + Default>(&self) -> Result<T> {
        self.parse()
            .with_context(|| format!("Invalid JSON in {}", self.path.display()))
    }

    // Recover syntax damage in legacy instances, never unknown schemas.
    pub fn legacy<T: DeserializeOwned + Default>(&self) -> Result<(T, bool)> {
        match self.parse() {
            Ok(data) => Ok((data, false)),
            Err(error) if error.is_syntax() || error.is_eof() => Ok((T::default(), true)),
            Err(error) => Err(error)
                .with_context(|| format!("Unsupported settings in {}", self.path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::Client;

    #[test]
    fn a_settings_review_uses_one_revision_for_the_choice_and_its_stamp() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("settings.json");
        let absent = Settings::open(&path)?;
        let first = b"\xef\xbb\xbf{\"maxMemory\":3.5,\"offlineUsername\":\"Original\"}";
        write_bytes(&path, first)?;
        let original = Settings::open(&path)?;
        let digest = fingerprint(&path)?;
        write_bytes(&path, br#"{"maxMemory":8,"offlineUsername":"Current"}"#)?;

        assert_eq!(absent.read::<Client>()?.max_memory, 2.);
        assert!(absent.stamp().is_none());
        assert_eq!(original.read::<Client>()?.max_memory, 3.5);
        assert_eq!(
            original.read::<serde_json::Value>()?["offlineUsername"],
            "Original"
        );
        assert_eq!(original.stamp(), digest);
        assert_ne!(original.stamp(), fingerprint(&path)?);
        assert_eq!(Settings::open(&path)?.read::<Client>()?.max_memory, 8.);
        Ok(())
    }
}
