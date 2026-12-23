//! 定长环形缓冲：固定内存、无频繁分配（低配机验收项）。

/// 定长环形缓冲（FIFO，容量满后覆盖最旧数据）。
///
/// 内存布局固定为 `capacity * size_of::<T>()`，push 不分配。
pub struct RingBuffer<T> {
    buf: Vec<T>,
    /// 下一个写入位置
    head: usize,
    len: usize,
}

impl<T> RingBuffer<T> {
    pub fn with_capacity(capacity: usize) -> Self {
        assert!(capacity > 0, "capacity must be > 0");
        Self {
            buf: Vec::with_capacity(capacity),
            head: 0,
            len: 0,
        }
    }

    pub fn push(&mut self, value: T) {
        if self.buf.len() < self.buf.capacity() {
            self.buf.push(value);
            self.head = self.buf.len() % self.buf.capacity();
            self.len = self.buf.len();
        } else {
            self.buf[self.head] = value;
            self.head = (self.head + 1) % self.buf.capacity();
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn capacity(&self) -> usize {
        self.buf.capacity()
    }

    /// 按时间正序迭代（最旧 → 最新）
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        let cap = self.buf.capacity();
        let start = if self.len < cap { 0 } else { self.head };
        self.buf
            .iter()
            .skip(start)
            .chain(self.buf.iter().take(start))
    }

    pub fn last(&self) -> Option<&T> {
        if self.len == 0 {
            return None;
        }
        let cap = self.buf.capacity();
        let idx = if self.len < cap {
            self.len - 1
        } else {
            (self.head + cap - 1) % cap
        };
        self.buf.get(idx)
    }

    pub fn clear(&mut self) {
        self.buf.clear();
        self.head = 0;
        self.len = 0;
    }
}

impl<T: Clone> RingBuffer<T> {
    /// 复制为按时间正序的 Vec（供绘图快照使用）
    pub fn to_vec(&self) -> Vec<T> {
        self.iter().cloned().collect()
    }
}

/// 统计摘要（min / max / avg）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    pub min: f64,
    pub max: f64,
    pub avg: f64,
}

/// 对迭代器求统计；空序列返回 None
pub fn stats_of(values: impl Iterator<Item = f64>) -> Option<Stats> {
    let mut iter = values.peekable();
    let first = *iter.peek()?;
    let mut min = first;
    let mut max = first;
    let mut sum = 0.0;
    let mut n = 0u64;
    for v in iter {
        if v < min {
            min = v;
        }
        if v > max {
            max = v;
        }
        sum += v;
        n += 1;
    }
    if n == 0 {
        None
    } else {
        Some(Stats {
            min,
            max,
            avg: sum / n as f64,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ring_buffer_order() {
        let mut rb: RingBuffer<i32> = RingBuffer::with_capacity(5);
        for i in 1..=3 {
            rb.push(i);
        }
        assert_eq!(rb.len(), 3);
        assert_eq!(rb.to_vec(), vec![1, 2, 3]);
        assert_eq!(rb.last(), Some(&3));

        for i in 4..=7 {
            rb.push(i);
        }
        assert_eq!(rb.len(), 5);
        assert_eq!(rb.to_vec(), vec![3, 4, 5, 6, 7]);
        assert_eq!(rb.last(), Some(&7));
    }

    #[test]
    fn test_ring_buffer_exact_capacity() {
        let mut rb: RingBuffer<u8> = RingBuffer::with_capacity(2);
        rb.push(10);
        rb.push(20);
        assert_eq!(rb.to_vec(), vec![10, 20]);
        rb.push(30);
        assert_eq!(rb.to_vec(), vec![20, 30]);
        rb.push(40);
        assert_eq!(rb.to_vec(), vec![30, 40]);
    }

    #[test]
    fn test_ring_buffer_clear() {
        let mut rb: RingBuffer<f32> = RingBuffer::with_capacity(4);
        rb.push(1.0);
        rb.clear();
        assert!(rb.is_empty());
        assert_eq!(rb.to_vec(), Vec::<f32>::new());
    }

    #[test]
    fn test_stats() {
        let s = stats_of([1.0, 2.0, 3.0, 6.0].into_iter()).unwrap();
        assert_eq!(s.min, 1.0);
        assert_eq!(s.max, 6.0);
        assert_eq!(s.avg, 3.0);
        assert!(stats_of(Vec::<f64>::new().into_iter()).is_none());
    }
}

#[cfg(test)]
mod tests_last {
    use super::*;

    #[test]
    fn test_last_with_wraparound() {
        let mut rb: RingBuffer<u8> = RingBuffer::with_capacity(5);
        for i in 1..=5 {
            rb.push(i);
        }
        assert_eq!(rb.last(), Some(&5));
        rb.push(6);
        assert_eq!(rb.last(), Some(&6));
        assert_eq!(rb.to_vec(), vec![2, 3, 4, 5, 6]);
        rb.push(7);
        assert_eq!(rb.last(), Some(&7));
        assert_eq!(rb.to_vec(), vec![3, 4, 5, 6, 7]);
    }
}
