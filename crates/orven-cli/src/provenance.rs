use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct BuildProvenance {
    pub product: &'static str,
    pub version: &'static str,
    pub source_revision: Option<&'static str>,
    pub source_state: &'static str,
    pub rustc: &'static str,
    pub target: &'static str,
}

pub const fn build_provenance() -> BuildProvenance {
    BuildProvenance {
        product: "OrvenDB",
        version: env!("CARGO_PKG_VERSION"),
        source_revision: option_env!("ORVENDB_SOURCE_REVISION"),
        source_state: env!("ORVENDB_SOURCE_STATE"),
        rustc: env!("ORVENDB_BUILD_RUSTC"),
        target: env!("ORVENDB_BUILD_TARGET"),
    }
}
