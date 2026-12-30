use yi_runtime::journal::{Fs, RealFs};

/// The real writes with no device flush, for a test that loses no page cache: the flush reaches
/// only a power cut, and was nine tenths of a plan test's wall time on a loaded Mac.
pub struct Unflushed;

impl Fs for Unflushed {
    fn write_all(&self, file: &mut std::fs::File, bytes: &[u8]) -> std::io::Result<()> {
        RealFs.write_all(file, bytes)
    }

    fn sync_data(&self, _file: &std::fs::File) -> std::io::Result<()> {
        Ok(())
    }

    fn sync_all(&self, _file: &std::fs::File) -> std::io::Result<()> {
        Ok(())
    }
}
