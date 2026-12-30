use private_fs::PrivateFile;

pub(crate) fn seek_to(file: &mut impl io::Seek, offset: u64) -> io::Result<()> {
    loop {
        match file.seek(io::SeekFrom::Start(offset)) {
            Ok(position) if position == offset => return Ok(()),
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "file seek returned an unexpected position",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}
use std::fs::File;
use std::io;

pub(crate) fn duplicate_file(file: &PrivateFile) -> io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle;
        file.as_handle().try_clone_to_owned().map(File::from)
    }
    #[cfg(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "freebsd",
        target_os = "netbsd"
    ))]
    {
        use std::os::fd::AsFd;
        file.as_fd().try_clone_to_owned().map(File::from)
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "macos",
        target_os = "freebsd",
        target_os = "netbsd"
    )))]
    {
        let _ = file;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "private file handle duplication is unavailable on this platform",
        ))
    }
}
