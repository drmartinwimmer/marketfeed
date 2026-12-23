use crate::config::SourceMode;
use crate::error::SeriesError;
use crate::numeric::FloatExt;
use crate::series::{SeriesPoint, SeriesTrack};
use crate::validation::RuleDiagnostic;
use crate::validation::rules::{cross_source, value_sanity};
use chrono::NaiveDate;
use std::cmp::Ordering;
use std::iter::Peekable;

/// Boxed streaming iterator of chronological [`SeriesPoint`] observations.
pub(crate) type BoxedPointIter<'a> =
    Box<dyn Iterator<Item = Result<SeriesPoint, SeriesError>> + 'a>;

/// Item flowing through a composed track stream: either a valid observation or a source-level
/// diagnostic emitted during validation.
pub(crate) enum TrackItem {
    Point(SeriesPoint),
    Diagnostic(RuleDiagnostic),
}

/// Boxed streaming iterator of composed [`TrackItem`]s.
pub(crate) type BoxedTrackIter<'a> = Box<dyn Iterator<Item = Result<TrackItem, SeriesError>> + 'a>;

/// Filters a chronological point stream by a calendar-date predicate.
pub(crate) struct DateFilterIter<I, F> {
    iter: I,
    predicate: F,
}

impl<I, F> DateFilterIter<I, F> {
    pub(crate) fn new(iter: I, predicate: F) -> Self {
        Self { iter, predicate }
    }
}

impl<I, F> Iterator for DateFilterIter<I, F>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
    F: FnMut(NaiveDate) -> bool,
{
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        for item in self.iter.by_ref() {
            match item {
                Ok(pt) if (self.predicate)(pt.date) => return Some(Ok(pt)),
                Ok(_) => {}
                Err(err) => return Some(Err(err)),
            }
        }
        None
    }
}

/// Multiplies every point in a stream by a finite positive scale factor.
pub(crate) struct ScaleIter<I> {
    iter: I,
    scale: f64,
}

impl<I> ScaleIter<I> {
    pub(crate) const fn new(iter: I, scale: f64) -> Self {
        Self { iter, scale }
    }
}

impl<I> Iterator for ScaleIter<I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.iter.next()?;
        Some(item.and_then(|pt| {
            let scaled =
                (pt.value * self.scale).require_finite(|| SeriesError::ScaledValueOverflow {
                    date: pt.date,
                    value: pt.value,
                    scale: self.scale,
                })?;
            Ok(SeriesPoint::new(pt.date, scaled))
        }))
    }
}

/// Streaming deduplicator over a date-sorted point stream that retains the latest observation
/// whenever multiple records share the same calendar date.
pub(crate) struct DedupByDateIter<I> {
    iter: I,
    pending: Option<SeriesPoint>,
}

impl<I> DedupByDateIter<I> {
    pub(crate) const fn new(iter: I) -> Self {
        Self {
            iter,
            pending: None,
        }
    }
}

impl<I> Iterator for DedupByDateIter<I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    type Item = Result<SeriesPoint, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        for item in self.iter.by_ref() {
            let next_pt = match item {
                Ok(pt) => pt,
                Err(err) => return Some(Err(err)),
            };
            match self.pending {
                None => self.pending = Some(next_pt),
                Some(prev) if prev.date == next_pt.date => self.pending = Some(next_pt),
                Some(prev) => {
                    self.pending = Some(next_pt);
                    return Some(Ok(prev));
                }
            }
        }
        self.pending.take().map(Ok)
    }
}

/// Filters track observations for domain validity (`> 0` close, `> 0` dividend, `> 0 && != 1`
/// split) and optionally forwards invalid-value diagnostics into the [`TrackItem`] stream.
pub(crate) struct ValueFilterIter<I> {
    iter: I,
    track: SeriesTrack,
    source_label: Option<String>,
}

impl<I> ValueFilterIter<I> {
    pub(crate) const fn new(iter: I, track: SeriesTrack, source_label: Option<String>) -> Self {
        Self {
            iter,
            track,
            source_label,
        }
    }
}

impl<I> Iterator for ValueFilterIter<I>
where
    I: Iterator<Item = Result<SeriesPoint, SeriesError>>,
{
    type Item = Result<TrackItem, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        for item in self.iter.by_ref() {
            let pt = match item {
                Ok(pt) => pt,
                Err(err) => return Some(Err(err)),
            };
            if let Some(label) = self.source_label.as_deref()
                && let Some(diag) = value_sanity::check_track_point_value(self.track, pt, label)
            {
                return Some(Ok(TrackItem::Diagnostic(diag)));
            }
            if is_track_point_retained(self.track, pt.value) {
                return Some(Ok(TrackItem::Point(pt)));
            }
        }
        None
    }
}

fn is_track_point_retained(track: SeriesTrack, value: f64) -> bool {
    match track {
        SeriesTrack::Day | SeriesTrack::Dividend => value > 0.0,
        SeriesTrack::Split => value > 0.0 && !value.approx_eq(1.0, 1e-12),
        SeriesTrack::Adjustment => value.is_finite(),
    }
}

/// Streaming merge iterator combining two chronologically ascending [`TrackItem`] streams
/// according to [`SourceMode`] (`Amend`, `Overwrite`, or `Validate`) without intermediate
/// collection copies.
pub(crate) struct CombineIter<L, R>
where
    L: Iterator<Item = Result<TrackItem, SeriesError>>,
    R: Iterator<Item = Result<TrackItem, SeriesError>>,
{
    left: Peekable<L>,
    right: Peekable<R>,
    mode: SourceMode,
    validation: Option<(String, f64)>,
    pending_diag: Option<RuleDiagnostic>,
}

impl<L, R> CombineIter<L, R>
where
    L: Iterator<Item = Result<TrackItem, SeriesError>>,
    R: Iterator<Item = Result<TrackItem, SeriesError>>,
{
    pub(crate) fn new(
        left: L,
        right: R,
        mode: SourceMode,
        validation: Option<(String, f64)>,
    ) -> Self {
        Self {
            left: left.peekable(),
            right: right.peekable(),
            mode,
            validation,
            pending_diag: None,
        }
    }

    fn peek_point(
        iter: &mut Peekable<impl Iterator<Item = Result<TrackItem, SeriesError>>>,
    ) -> Option<SeriesPoint> {
        match iter.peek() {
            Some(Ok(TrackItem::Point(pt))) => Some(*pt),
            _ => None,
        }
    }

    fn drain_non_point(
        iter: &mut Peekable<impl Iterator<Item = Result<TrackItem, SeriesError>>>,
    ) -> Option<Result<TrackItem, SeriesError>> {
        if matches!(iter.peek(), Some(Ok(TrackItem::Diagnostic(_)) | Err(_))) {
            return iter.next();
        }
        None
    }
}

impl<L, R> Iterator for CombineIter<L, R>
where
    L: Iterator<Item = Result<TrackItem, SeriesError>>,
    R: Iterator<Item = Result<TrackItem, SeriesError>>,
{
    type Item = Result<TrackItem, SeriesError>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(diag) = self.pending_diag.take() {
            return Some(Ok(TrackItem::Diagnostic(diag)));
        }

        for _ in 0..usize::MAX {
            if let Some(passthrough) = Self::drain_non_point(&mut self.left) {
                return Some(passthrough);
            }
            if let Some(passthrough) = Self::drain_non_point(&mut self.right) {
                return Some(passthrough);
            }

            let pair = match (
                Self::peek_point(&mut self.left),
                Self::peek_point(&mut self.right),
            ) {
                (Some(l), Some(r)) => match l.date.cmp(&r.date) {
                    Ordering::Equal => {
                        let _ = self.left.next();
                        let _ = self.right.next();
                        (Some(l), Some(r))
                    }
                    Ordering::Less => {
                        let _ = self.left.next();
                        (Some(l), None)
                    }
                    Ordering::Greater => {
                        let _ = self.right.next();
                        (None, Some(r))
                    }
                },
                (Some(l), None) => {
                    let _ = self.left.next();
                    (Some(l), None)
                }
                (None, Some(r)) => {
                    let _ = self.right.next();
                    (None, Some(r))
                }
                (None, None) => return None,
            };

            let diag = self.validation.as_ref().and_then(|(label, tolerance)| {
                cross_source::check_cross_source_pair(pair, self.mode, label, *tolerance)
            });

            let emitted_point = match (self.mode, pair) {
                (SourceMode::Amend, (Some(l), _)) => Some(l),
                (SourceMode::Amend, (None, Some(r))) => Some(r),
                (SourceMode::Overwrite, (_, Some(r))) => Some(r),
                (SourceMode::Overwrite, (Some(l), None)) => Some(l),
                (SourceMode::Validate | SourceMode::Skip, (Some(l), _)) => Some(l),
                (SourceMode::Validate | SourceMode::Skip, (None, _)) => None,
                (SourceMode::Amend | SourceMode::Overwrite, (None, None)) => None,
            };

            match (emitted_point, diag) {
                (Some(pt), Some(d)) => {
                    self.pending_diag = Some(d);
                    return Some(Ok(TrackItem::Point(pt)));
                }
                (Some(pt), None) => return Some(Ok(TrackItem::Point(pt))),
                (None, Some(d)) => return Some(Ok(TrackItem::Diagnostic(d))),
                (None, None) => {}
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    fn pt(day: u32, value: f64) -> Result<SeriesPoint, Box<dyn std::error::Error>> {
        let date = NaiveDate::from_ymd_opt(2025, 1, day).ok_or("invalid date")?;
        Ok(SeriesPoint::new(date, value))
    }

    #[googletest::test]
    fn dedup_by_date_retains_latest_observation_per_day() -> Result<(), Box<dyn std::error::Error>>
    {
        let raw = vec![
            Ok(pt(1, 10.0)?),
            Ok(pt(1, 11.0)?),
            Ok(pt(2, 20.0)?),
            Ok(pt(3, 30.0)?),
            Ok(pt(3, 31.0)?),
            Ok(pt(3, 32.0)?),
        ];
        let deduped: Vec<SeriesPoint> =
            DedupByDateIter::new(raw.into_iter()).collect::<Result<Vec<_>, _>>()?;
        assert_that!(
            &deduped,
            eq(&vec![pt(1, 11.0)?, pt(2, 20.0)?, pt(3, 32.0)?])
        );
        Ok(())
    }

    #[googletest::test]
    fn combine_iter_applies_amend_and_overwrite_without_copies()
    -> Result<(), Box<dyn std::error::Error>> {
        let left = vec![
            Ok(TrackItem::Point(pt(1, 100.0)?)),
            Ok(TrackItem::Point(pt(2, 200.0)?)),
        ];
        let right = vec![
            Ok(TrackItem::Point(pt(2, 210.0)?)),
            Ok(TrackItem::Point(pt(3, 300.0)?)),
        ];

        let amended: Vec<SeriesPoint> =
            CombineIter::new(left.into_iter(), right.into_iter(), SourceMode::Amend, None)
                .filter_map(|item| match item {
                    Ok(TrackItem::Point(p)) => Some(Ok(p)),
                    Ok(TrackItem::Diagnostic(_)) => None,
                    Err(e) => Some(Err(e)),
                })
                .collect::<Result<Vec<_>, _>>()?;
        assert_that!(
            &amended,
            eq(&vec![pt(1, 100.0)?, pt(2, 200.0)?, pt(3, 300.0)?])
        );

        let left2 = vec![
            Ok(TrackItem::Point(pt(1, 100.0)?)),
            Ok(TrackItem::Point(pt(2, 200.0)?)),
        ];
        let right2 = vec![
            Ok(TrackItem::Point(pt(2, 210.0)?)),
            Ok(TrackItem::Point(pt(3, 300.0)?)),
        ];
        let overwritten: Vec<SeriesPoint> = CombineIter::new(
            left2.into_iter(),
            right2.into_iter(),
            SourceMode::Overwrite,
            None,
        )
        .filter_map(|item| match item {
            Ok(TrackItem::Point(p)) => Some(Ok(p)),
            Ok(TrackItem::Diagnostic(_)) => None,
            Err(e) => Some(Err(e)),
        })
        .collect::<Result<Vec<_>, _>>()?;
        assert_that!(
            &overwritten,
            eq(&vec![pt(1, 100.0)?, pt(2, 210.0)?, pt(3, 300.0)?])
        );
        Ok(())
    }
}
