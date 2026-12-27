use std::collections::VecDeque;

#[derive(Debug)]
pub struct History<T> {
    entries: VecDeque<T>,
    capacity: usize,
}

impl<T> History<T> {
    pub fn new(capacity: usize) -> Option<Self> {
        if capacity == 0 {
            return None;
        }

        Some(Self {
            entries: VecDeque::new(),
            capacity,
        })
    }

    pub fn push(&mut self, entry: T) -> Option<T> {
        let removed = if self.entries.len() >= self.capacity {
            self.entries.pop_front()
        } else {
            None
        };

        self.entries.push_back(entry);

        removed
    }

    pub fn latest(&self) -> Option<&T> {
        self.entries.back()
    }

    pub fn oldest(&self) -> Option<&T> {
        self.entries.front()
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

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.entries.iter()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero_capacity() {
        assert!(History::<u32>::new(0).is_none());
    }

    #[test]
    fn stores_entries_in_order() {
        let mut history = History::new(3).unwrap();

        history.push(10);
        history.push(20);
        history.push(30);

        assert_eq!(history.len(), 3);
        assert_eq!(history.oldest(), Some(&10));
        assert_eq!(history.latest(), Some(&30));
    }

    #[test]
    fn removes_oldest_entry_when_full() {
        let mut history = History::new(3).unwrap();

        history.push(10);
        history.push(20);
        history.push(30);

        let removed = history.push(40);

        assert_eq!(removed, Some(10));
        assert_eq!(history.len(), 3);
        assert_eq!(history.oldest(), Some(&20));
        assert_eq!(history.latest(), Some(&40));
    }

    #[test]
    fn clears_history() {
        let mut history = History::new(3).unwrap();

        history.push(10);
        history.push(20);

        history.clear();

        assert!(history.is_empty());
        assert_eq!(history.latest(), None);
        assert_eq!(history.capacity(), 3);
    }

    #[test]
    fn iterates_in_chronological_order() {
        let mut history = History::new(3).unwrap();

        history.push(1);
        history.push(2);
        history.push(3);
        history.push(4);

        let values: Vec<u32> = history.iter().copied().collect();

        assert_eq!(values, vec![2, 3, 4]);
    }
}
