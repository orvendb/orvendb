use orven_core::durability::DurabilityMode;
use orven_storage::{
    IntegrityOptions, PageSizeCandidate, ReadOnlyStorage, SegmentLayout, StorageConfig,
};
use serde_json::{Value, json};

use crate::diagnostic::CliError;

#[derive(clap::Args)]
pub struct InspectionArguments {
    #[arg(long)]
    pub data_dir: std::path::PathBuf,
    #[arg(long, default_value_t = 4096)]
    pub page_size_bytes: u64,
    #[arg(long)]
    pub pages_per_segment: u32,
    #[arg(long, default_value_t = 1_048_576)]
    pub maximum_segments: u32,
    #[arg(long, default_value_t = 65_536)]
    pub maximum_pages: u64,
    #[arg(long, default_value_t = 64)]
    pub maximum_issues: usize,
}

pub fn inspect(arguments: InspectionArguments) -> Result<Value, CliError> {
    let config = StorageConfig::new(
        arguments.data_dir,
        arguments.page_size_bytes,
        arguments.page_size_bytes,
        DurabilityMode::Synchronous,
    )
    .map_err(orven_core::Error::from)?;
    let page_size =
        PageSizeCandidate::try_from(arguments.page_size_bytes).map_err(orven_core::Error::from)?;
    let layout = SegmentLayout::new(
        page_size,
        arguments.pages_per_segment,
        arguments.maximum_segments,
    )
    .map_err(orven_core::Error::from)?;
    let options = IntegrityOptions::new(arguments.maximum_pages, arguments.maximum_issues)
        .map_err(orven_core::Error::from)?;
    let storage = ReadOnlyStorage::open(&config).map_err(orven_core::Error::from)?;
    let report = storage
        .inspect_integrity(layout, options)
        .map_err(orven_core::Error::from)?;
    let io = storage.io_stats();
    storage.close().map_err(orven_core::Error::from)?;
    Ok(json!({
        "scope":"ownership_manifest_allocator_segments_page_frames",
        "store_id":report.store_id.as_str(),
        "clean":report.is_clean(),
        "complete":report.complete,
        "segments":report.segments,
        "scanned_slots":report.scanned_slots,
        "initialized_pages":report.initialized_pages,
        "empty_slots":report.empty_slots,
        "unwritten_reserved_slots":report.unwritten_reserved_slots,
        "issue_count":report.issue_count,
        "issues_truncated":report.issue_count>report.issues.len() as u64,
        "issues":report.issues.iter().map(|issue|json!({"segment":issue.segment.map(|segment|segment.0),"page_slot":issue.page_slot,"code":issue.code})).collect::<Vec<_>>()
        ,"io":{
            "scope":"explicit_data_io_and_sync",
            "data_read_operations":io.data_read_operations,"data_bytes_read":io.data_bytes_read,"data_read_failures":io.data_read_failures,"data_read_interruptions":io.data_read_interruptions,
            "data_write_operations":io.data_write_operations,"data_bytes_written":io.data_bytes_written,"data_write_failures":io.data_write_failures,"data_write_interruptions":io.data_write_interruptions,
            "explicit_file_sync_attempts":io.explicit_file_sync_attempts,"explicit_file_sync_failures":io.explicit_file_sync_failures,"explicit_directory_sync_attempts":io.explicit_directory_sync_attempts,"explicit_directory_sync_failures":io.explicit_directory_sync_failures
        }
    }))
}
