//! `.build.info` and build configs: which build an installed product runs.

use std::collections::BTreeMap;

use crate::Error;
use crate::Result;
use crate::bytes::parse_hex;
use crate::format_error;

/// One installed product's row in `.build.info` (pipe-separated, typed header).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildInfo {
    pub product: String,
    pub version: String,
    /// Names the build config under `Data/config`.
    pub build_key: [u8; 16],
}

/// Finds `product`'s row. A shared Battle.net install lists every installed product.
pub fn product(text: &str, product: &str) -> Result<BuildInfo> {
    let mut lines = text.lines().filter(|line| !line.trim().is_empty());
    let header = lines
        .next()
        .ok_or_else(|| format_error(".build.info", "empty"))?;
    let columns: Vec<&str> = header
        .split('|')
        .map(|column| column.split('!').next().unwrap_or(column))
        .collect();
    let column = |name: &str| {
        columns
            .iter()
            .position(|column| *column == name)
            .ok_or_else(|| format_error(".build.info", format!("no {name} column")))
    };
    let product_column = column("Product")?;
    let build_column = column("Build Key")?;
    let version_column = column("Version")?;
    for line in lines {
        let fields: Vec<&str> = line.split('|').collect();
        if fields.get(product_column) != Some(&product) {
            continue;
        }
        let build_key = fields.get(build_column).copied().unwrap_or_default();
        return Ok(BuildInfo {
            product: product.to_owned(),
            version: fields
                .get(version_column)
                .copied()
                .unwrap_or_default()
                .to_owned(),
            build_key: parse_hex(build_key, ".build.info")?,
        });
    }
    Err(Error::UnknownProduct(product.to_owned()))
}

/// The keys we need from a build config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildConfig {
    /// Content key of the root manifest.
    pub root: [u8; 16],
    /// Encoding key of the encoding table (it can't be looked up in itself).
    pub encoding: [u8; 16],
    pub build_name: Option<String>,
}

/// Parses a build config (`key = value value` lines).
pub fn build_config(text: &str) -> Result<BuildConfig> {
    let values: BTreeMap<&str, Vec<&str>> = text
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim(), value.split_whitespace().collect()))
        .collect();
    let first = |key: &str, index: usize| {
        values
            .get(key)
            .and_then(|value| value.get(index))
            .copied()
            .ok_or_else(|| format_error("build config", format!("no {key}")))
    };
    Ok(BuildConfig {
        root: parse_hex(first("root", 0)?, "build config")?,
        encoding: parse_hex(first("encoding", 1)?, "build config")?,
        build_name: first("build-name", 0).ok().map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use testresult::TestResult;

    use super::build_config;
    use super::product;

    const BUILD_INFO: &str = "\
Branch!STRING:0|Active!DEC:1|Build Key!HEX:16|Version!STRING:0|Product!STRING:0
eu|1|505802ef9c3ac9cfbaea9006ce9e464c|12.1.5.70961|wow
eu|1|7a16decda3672d84db0d34d0784fda98|1.60.1.71139|wowf
";

    #[test]
    fn finds_the_product_row() -> TestResult {
        let info = product(BUILD_INFO, "wowf")?;
        assert_eq!(info.version, "1.60.1.71139");
        assert_eq!(info.build_key[..2], [0x7a, 0x16]);
        assert!(product(BUILD_INFO, "wow_classic").is_err());
        Ok(())
    }

    #[test]
    fn reads_root_and_encoding_keys() -> TestResult {
        let config = build_config(
            "# Build Configuration\n\nroot = 000102030405060708090a0b0c0d0e0f\n\
             encoding = ffffffffffffffffffffffffffffffff 101112131415161718191a1b1c1d1e1f\n\
             build-name = WOW-1patch1_Retail\n",
        )?;
        assert_eq!(config.root[15], 0x0f);
        assert_eq!(config.encoding[0], 0x10);
        assert_eq!(config.build_name.as_deref(), Some("WOW-1patch1_Retail"));
        Ok(())
    }
}
