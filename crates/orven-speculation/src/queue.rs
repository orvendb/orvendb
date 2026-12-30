use std::collections::VecDeque;

use orven_core::{Error, ErrorKind};

pub struct BoundedQueue<T> {
    entries: VecDeque<T>,
    capacity: usize,
}

pub struct QueueFull<T> {
    pub item: T,
}

impl<T> BoundedQueue<T> {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> {
        self.entries.iter()
    }
    pub(crate) fn remove(&mut self, index: usize) -> Option<T> {
        self.entries.remove(index)
    }
    pub fn new(capacity: usize) -> Result<Self, Error> {
        if capacity == 0 || capacity > 65_536 {
            return Err(Error::new(ErrorKind::InvalidInput));
        }
        let mut entries = VecDeque::new();
        entries
            .try_reserve_exact(capacity)
            .map_err(|error| Error::with_source(ErrorKind::ResourceExhausted, error))?;
        Ok(Self { entries, capacity })
    }
    pub fn try_push(&mut self, item: T) -> Result<(), QueueFull<T>> {
        if self.entries.len() >= self.capacity {
            return Err(QueueFull { item });
        }
        self.entries.push_back(item);
        Ok(())
    }
    pub fn try_pop(&mut self) -> Option<T> {
        self.entries.pop_front()
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn capacity(&self) -> usize {
        self.capacity
    }
}
