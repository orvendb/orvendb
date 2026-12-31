use orven_core::{Error, ErrorKind, clock::Timestamp};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "IntervalWire", into = "IntervalWire")]
pub struct ValidityInterval {
    from: Option<i64>,
    until: Option<i64>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IntervalWire {
    from: Option<i64>,
    until: Option<i64>,
}
impl ValidityInterval {
    pub fn encode(self) -> orven_core::Result<Vec<u8>> {
        let mut out = b"ORVINT01".to_vec();
        out.extend(
            serde_json::to_vec(&self)
                .map_err(|e| orven_core::Error::with_source(ErrorKind::InvalidInput, e))?,
        );
        Ok(out)
    }
    pub fn decode(bytes: &[u8]) -> orven_core::Result<Self> {
        if bytes.len() > 256 || bytes.get(..8) != Some(b"ORVINT01") {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        serde_json::from_slice(
            bytes
                .get(8..)
                .ok_or_else(|| Error::new(ErrorKind::InvalidInput))?,
        )
        .map_err(|e| orven_core::Error::with_source(ErrorKind::InvalidInput, e))
    }

    pub fn new(from: Option<Timestamp>, until: Option<Timestamp>) -> orven_core::Result<Self> {
        if matches!((from,until),(Some(a),Some(b))if a>b) {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        Ok(Self {
            from: from.map(Timestamp::unix_micros),
            until: until.map(Timestamp::unix_micros),
        })
    }
    pub fn start(self) -> Option<Timestamp> {
        self.from.map(Timestamp::from_unix_micros)
    }
    pub fn end(self) -> Option<Timestamp> {
        self.until.map(Timestamp::from_unix_micros)
    }
    pub fn contains(self, time: Timestamp) -> bool {
        self.start().is_none_or(|t| time >= t) && self.end().is_none_or(|t| time < t)
    }
    pub fn is_subset_of(self, outer: Self) -> bool {
        outer
            .start()
            .is_none_or(|a| self.start().is_some_and(|b| b >= a))
            && outer
                .end()
                .is_none_or(|a| self.end().is_some_and(|b| b <= a))
    }
}
impl TryFrom<IntervalWire> for ValidityInterval {
    type Error = Error;
    fn try_from(v: IntervalWire) -> Result<Self, Error> {
        Self::new(
            v.from.map(Timestamp::from_unix_micros),
            v.until.map(Timestamp::from_unix_micros),
        )
    }
}
impl From<ValidityInterval> for IntervalWire {
    fn from(v: ValidityInterval) -> Self {
        Self {
            from: v.from,
            until: v.until,
        }
    }
}
