use crate::series::SeriesPoint;
use std::cmp::Ordering;
use std::iter::Peekable;

/// Streaming merge-zip iterator over two chronologically sorted [`SeriesPoint`] iterators.
///
/// Yields `(Some(l), Some(r))` when both iterators share the same date, `(Some(l), None)` when
/// `left` is earlier, and `(None, Some(r))` when `right` is earlier.
pub(crate) struct PointZip<L, R>
where
    L: Iterator<Item = SeriesPoint>,
    R: Iterator<Item = SeriesPoint>,
{
    left: Peekable<L>,
    right: Peekable<R>,
}

impl<L, R> PointZip<L, R>
where
    L: Iterator<Item = SeriesPoint>,
    R: Iterator<Item = SeriesPoint>,
{
    /// Creates a new [`PointZip`] over two sorted point streams.
    pub(crate) fn new(left: L, right: R) -> Self {
        Self {
            left: left.peekable(),
            right: right.peekable(),
        }
    }
}

impl<L, R> Iterator for PointZip<L, R>
where
    L: Iterator<Item = SeriesPoint>,
    R: Iterator<Item = SeriesPoint>,
{
    type Item = (Option<SeriesPoint>, Option<SeriesPoint>);

    fn next(&mut self) -> Option<Self::Item> {
        match (self.left.peek().copied(), self.right.peek().copied()) {
            (Some(l), Some(r)) => match l.date.cmp(&r.date) {
                Ordering::Equal => Some((self.left.next(), self.right.next())),
                Ordering::Less => Some((self.left.next(), None)),
                Ordering::Greater => Some((None, self.right.next())),
            },
            (Some(_), None) => Some((self.left.next(), None)),
            (None, Some(_)) => Some((None, self.right.next())),
            (None, None) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use googletest::prelude::*;

    fn pt(day: u32, value: f64) -> Result<SeriesPoint, Box<dyn std::error::Error>> {
        let date = NaiveDate::from_ymd_opt(2025, 1, day).ok_or("invalid date")?;
        Ok(SeriesPoint::new(date, value))
    }

    #[googletest::test]
    fn zip_sorted_streams_aligns_matching_dates_and_preserves_order()
    -> Result<(), Box<dyn std::error::Error>> {
        let left = vec![pt(1, 10.0)?, pt(3, 30.0)?, pt(5, 50.0)?];
        let right = vec![pt(2, 2.0)?, pt(3, 3.0)?, pt(6, 6.0)?];
        let zipped: Vec<_> = PointZip::new(left.into_iter(), right.into_iter()).collect();

        assert_that!(
            &zipped,
            eq(&vec![
                (Some(pt(1, 10.0)?), None),
                (None, Some(pt(2, 2.0)?)),
                (Some(pt(3, 30.0)?), Some(pt(3, 3.0)?)),
                (Some(pt(5, 50.0)?), None),
                (None, Some(pt(6, 6.0)?)),
            ])
        );
        Ok(())
    }
}
