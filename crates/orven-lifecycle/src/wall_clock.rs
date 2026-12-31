use orven_core::{
    Error, ErrorKind,
    clock::{AuthoritativeClock, Timestamp},
};
pub struct WallClock;
impl AuthoritativeClock for WallClock {
    fn sample(&self) -> orven_core::Result<Timestamp> {
        let micros = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| Error::with_source(ErrorKind::InvalidInput, e))?
            .as_micros();
        Ok(Timestamp::from_unix_micros(
            i64::try_from(micros).map_err(|_| Error::new(ErrorKind::InvalidInput))?,
        ))
    }
}
