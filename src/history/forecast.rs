//! How a disk fills (V-523, V-617): the average of all that was added, newer
//! changes counting more. How long the average looks back is chosen by
//! replaying every past night with what was known then. The bounds come from
//! futures drawn from the measured days.
//!
//! Theil-Sen (V-532), the median growth between all pairs of nights a week
//! apart, is replayed and listed for comparison only: growth that comes
//! rarely looks like outliers to it.

use serde::{Deserialize, Serialize};

const DAY: f64 = 86_400.0;
const DAY_SECONDS: i64 = 86_400;
/// What rose this shortly before a drop was only there for a while.
const PASSING: i64 = 14 * DAY_SECONDS;
/// A drop above so many times the usual daily change is a cleanup (V-590).
const LARGE: i64 = 3;
/// A cleanup with another of a similar size within this time recurs.
const RECURRING: i64 = 100 * DAY_SECONDS;
/// A total that changed by more than this many percent is another disk, where
/// the measurement does not name the file system.
const OTHER_SIZE: i64 = 5;

/// A drop left out as a cleanup first takes back what had been added shortly
/// before it, newest first: otherwise a file that came and went would count as
/// growth, and a disk emptier than before would be forecast to fill up. Only
/// what rose above the usual (middle) pace is taken back, so that steady
/// growth between two cleanups stays.
pub(crate) fn take_back(changes: &mut [Change], now: i64, mut bytes: i64) {
    let pace = |c: &Change| c.bytes.max(0).saturating_mul(86_400) / c.seconds.max(1);
    let mut paces: Vec<i64> = changes.iter().map(pace).collect();
    paces.sort_unstable();
    let usual = paces
        .get(paces.len().saturating_sub(1) / 2)
        .copied()
        .unwrap_or(0);
    for change in changes.iter_mut().rev() {
        if bytes <= 0 || change.end < now - PASSING {
            break;
        }
        let above = change.bytes - usual.saturating_mul(change.seconds) / 86_400;
        let back = above.clamp(0, bytes);
        change.bytes -= back;
        bytes -= back;
    }
}

/// The half-lives tried, in days.
const HALF_LIVES: [u16; 5] = [14, 30, 90, 180, 365];
pub(crate) const USUAL: u16 = 90;
/// Fewer seconds of data: no replay.
const MIN_SPAN: i64 = 7 * DAY_SECONDS;
/// How far the replay looks ahead, in days.
const AHEAD: [usize; 2] = [7, 30];
/// So many past nights are replayed at most.
const REPLAYED: usize = 180;
/// Fewer replayed nights: the usual half-life stays.
const JUDGED_FROM: usize = 14;
/// Drawn futures for the numbers shown and for one replayed night.
const RUNS: usize = 1000;
const REPLAY_RUNS: usize = 200;
/// The futures end here: later is "more than ten years".
const HORIZON: usize = 3650;
/// Days drawn together (V-579), and the days of data from which on.
const BLOCK: usize = 7;
const BLOCKS_FROM: usize = 4 * BLOCK;
/// The forecast is a whole number of at most nine digits.
const MAX_DAYS: f64 = 999_999_999.0;

/// The change between two measurements.
#[derive(Clone, Copy, Debug)]
pub(super) struct Change {
    pub end: i64,
    pub seconds: i64,
    pub bytes: i64,
}

/// One measurement of a disk.
#[derive(Clone, Debug, Default)]
pub(super) struct Point {
    pub time: i64,
    pub used: i64,
    /// Used and free; 0 where only the use is known.
    pub total: i64,
    /// The file system, where the measurement names it.
    pub disk: Option<String>,
}

/// Whether `now` was measured on another disk than `was`.
fn swapped(was: &Point, now: &Point) -> bool {
    match (&was.disk, &now.disk) {
        (Some(a), Some(b)) => a != b,
        _ => {
            was.total > 0
                && (i128::from(now.total - was.total)).abs() * 100
                    > i128::from(was.total) * i128::from(OTHER_SIZE)
        }
    }
}

/// The growth between the measurements, as it was known at the last of them.
/// A disk swap is left out. A large drop is a cleanup: one that recurs is part
/// of the growth, a one-off is left out and takes back what had been added
/// shortly before it (V-590).
pub(super) fn changes(points: &[Point]) -> Vec<Change> {
    let mut all: Vec<(Change, bool)> = Vec::new();
    // The sizes of the changes a day so far, without the cleanups, sorted.
    let mut sizes: Vec<i64> = Vec::new();
    for pair in points.windows(2) {
        let (was, now) = (&pair[0], &pair[1]);
        if now.time <= was.time || swapped(was, now) {
            continue;
        }
        let change = Change {
            end: now.time,
            seconds: now.time - was.time,
            bytes: now.used - was.used,
        };
        let usual = sizes
            .get((sizes.len() * 9 / 10).min(sizes.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0);
        let days = change.seconds.max(DAY_SECONDS);
        let large = change.bytes < 0
            && i128::from(-change.bytes) * i128::from(DAY_SECONDS)
                > i128::from(usual) * i128::from(LARGE) * i128::from(days);
        if !large {
            let size = i128::from(change.bytes.saturating_abs()) * i128::from(DAY_SECONDS)
                / i128::from(days);
            let size = i64::try_from(size).unwrap_or(i64::MAX);
            sizes.insert(sizes.partition_point(|s| *s < size), size);
        }
        all.push((change, large));
    }
    let cleanups: Vec<Change> = all.iter().filter(|c| c.1).map(|c| c.0).collect();
    let recurs = |one: &Change| {
        cleanups.iter().any(|other| {
            other.end != one.end
                && (other.end - one.end).abs() <= RECURRING
                && other.bytes >= one.bytes.saturating_mul(2)
                && other.bytes.saturating_mul(2) <= one.bytes
        })
    };
    let mut found = Vec::with_capacity(all.len());
    for (change, large) in all {
        if large && !recurs(&change) {
            take_back(&mut found, change.end, -change.bytes);
        } else {
            found.push(change);
        }
    }
    found
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    Average,
    /// Listed only, never used.
    TheilSen,
}

/// What one way says and how well it did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Way {
    pub method: Method,
    /// Days until full; none without growth.
    pub days: Option<i64>,
    /// The days the disk lasts in 9 of 10 cases, and in 1 of 10.
    pub at_least: Option<i64>,
    pub at_most: Option<i64>,
    pub per_day: i64,
    /// What a typical month adds: the middle of the drawn ones.
    pub typical: Option<i64>,
    pub half_life: u16,
    /// By how many bytes the replayed forecasts missed on average.
    pub missed: Option<i64>,
    /// In how many percent of the replayed forecasts the disk did not grow
    /// more than the careful bound said.
    pub inside: Option<u8>,
    /// The replayed forecasts for 7 and for 30 days (V-583).
    pub judged: [u16; 2],
}

/// The days until a mark is reached: at the usual pace, and in the worst case
/// of 10 (V-580, V-588).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Until {
    pub days: Option<i64>,
    pub at_least: Option<i64>,
}

#[derive(Clone, Copy)]
struct Score {
    /// The mean miss for each horizon, too little counted twice.
    weighted: [f64; 2],
    /// The mean miss of all, counted alike.
    missed: f64,
    inside: f64,
    judged: [u16; 2],
    nights: usize,
}

fn span(changes: &[Change]) -> i64 {
    changes.iter().map(|c| c.seconds).sum()
}

#[allow(clippy::cast_precision_loss)]
fn decay(change_end: i64, now: i64, half_life: u16) -> f64 {
    0.5_f64.powf((now - change_end).max(0) as f64 / (f64::from(half_life) * DAY))
}

/// The growth in bytes a second with its standard error: all bytes added by
/// all time passed, newer changes counting more.
#[allow(clippy::cast_precision_loss)]
fn average(changes: &[Change], now: i64, half_life: u16) -> (f64, f64) {
    let weight = |c: &Change| decay(c.end, now, half_life);
    let (bytes, seconds) = changes.iter().fold((0.0, 0.0), |(b, s), c| {
        let w = weight(c);
        (b + w * c.bytes as f64, s + w * c.seconds as f64)
    });
    let by = bytes / seconds;
    let n = changes.len() as f64;
    let left: f64 = changes
        .iter()
        .map(|c| (weight(c) * (c.bytes as f64 - by * c.seconds as f64)).powi(2))
        .sum();
    let error = if changes.len() > 1 {
        (left * n / (n - 1.0)).sqrt() / seconds
    } else {
        0.0
    };
    (by, error)
}

/// Theil-Sen: the median of the growth between all pairs of nights at least a
/// week apart, of the last year, in bytes a second. None with less than a
/// week of data.
#[allow(clippy::cast_precision_loss)]
fn theil_sen(changes: &[Change]) -> Option<f64> {
    let changes = &changes[changes.len().saturating_sub(365)..];
    let mut level = vec![(0_i64, 0_i64)];
    for c in changes {
        let (seconds, bytes) = level[level.len() - 1];
        level.push((seconds + c.seconds, bytes + c.bytes));
    }
    let mut slopes = Vec::new();
    let mut first = 1;
    for (i, (from, was)) in level.iter().enumerate() {
        first = first.max(i + 1);
        while level.get(first).is_some_and(|l| l.0 - from < MIN_SPAN) {
            first += 1;
        }
        for (to, is) in level.get(first..).unwrap_or_default() {
            slopes.push((is - was) as f64 / (to - from) as f64);
        }
    }
    let middle = slopes.len() / 2;
    (!slopes.is_empty()).then(|| *slopes.select_nth_unstable_by(middle, f64::total_cmp).1)
}

/// The changes as whole days, counted back from the newest (V-579): the bytes
/// of each and its end. What is left of the oldest day is dropped.
#[allow(clippy::cast_precision_loss)]
fn daily(changes: &[Change]) -> Vec<(f64, i64)> {
    let mut found = Vec::new();
    let (mut bytes, mut filled, mut end) = (0.0, 0, 0);
    for c in changes.iter().rev() {
        let mut left = c.seconds;
        while left > 0 {
            if filled == 0 {
                end = c.end - (c.seconds - left);
            }
            let take = left.min(DAY_SECONDS - filled);
            bytes += c.bytes as f64 * take as f64 / c.seconds as f64;
            filled += take;
            left -= take;
            if filled == DAY_SECONDS {
                found.push((bytes, end));
                (bytes, filled) = (0.0, 0);
            }
        }
    }
    found.reverse();
    found
}

/// Futures drawn from the measured days, in blocks of consecutive days: each
/// day is the pace given, plus how a measured day differed from the average.
/// A generator of its own, so that the same data gives the same answer.
struct Futures {
    /// The difference of each day and the weights added up to it.
    days: Vec<(f64, f64)>,
    /// The standard error of the pace, in bytes a day (V-584).
    error: f64,
    state: u64,
    at: usize,
    left: usize,
}

impl Futures {
    fn new(changes: &[Change], now: i64, half_life: u16) -> Self {
        let (by, error) = average(changes, now, half_life);
        let mut sum = 0.0;
        let days = daily(changes)
            .into_iter()
            .map(|(bytes, end)| {
                sum += decay(end, now, half_life);
                (bytes - by * DAY, sum)
            })
            .collect();
        Self {
            days,
            error: error * DAY,
            state: (now.unsigned_abs() / 86_400) ^ 0x9E37_79B9_7F4A_7C15,
            at: 0,
            left: 0,
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn uniform(&mut self) -> f64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (self.state >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// How much the pace of one future differs: how well it is known.
    fn doubt(&mut self) -> f64 {
        let radius = (-2.0 * (1.0 - self.uniform()).ln()).sqrt();
        radius * (std::f64::consts::TAU * self.uniform()).cos() * self.error
    }

    /// A new future: it starts with a new block.
    fn start(&mut self) {
        self.left = 0;
    }

    fn day(&mut self) -> f64 {
        if self.days.is_empty() {
            return 0.0;
        }
        if self.left == 0 {
            let total = self.days.last().map_or(0.0, |d| d.1);
            let drawn = self.uniform() * total;
            self.at = self.days.partition_point(|d| d.1 <= drawn);
            self.left = if self.days.len() >= BLOCKS_FROM {
                BLOCK
            } else {
                1
            };
        }
        let found = self.days[self.at % self.days.len()].0;
        self.at += 1;
        self.left -= 1;
        found
    }

    /// What `runs` futures at `pace` bytes a day add in [`AHEAD`] days,
    /// sorted; with `unsure` each has its own doubt about the pace.
    fn sums(&mut self, pace: f64, runs: usize, unsure: bool) -> [Vec<f64>; 2] {
        let mut found = [Vec::with_capacity(runs), Vec::with_capacity(runs)];
        for _ in 0..runs {
            self.start();
            let pace = pace + if unsure { self.doubt() } else { 0.0 };
            let mut sum = 0.0;
            for day in 1..=AHEAD[1] {
                sum += pace + self.day();
                if day == AHEAD[0] {
                    found[0].push(sum);
                }
            }
            found[1].push(sum);
        }
        for list in &mut found {
            list.sort_by(f64::total_cmp);
        }
        found
    }

    /// The days until `free` bytes are taken at `pace`, in [`RUNS`] futures,
    /// sorted.
    fn until(&mut self, pace: f64, free: f64) -> Vec<usize> {
        let mut found: Vec<usize> = (0..RUNS)
            .map(|_| {
                self.start();
                let pace = pace + self.doubt();
                let mut sum = 0.0;
                (1..=HORIZON)
                    .find(|_| {
                        sum += pace + self.day();
                        // Half a byte: sums differ in the last bit.
                        sum + 0.5 >= free
                    })
                    .unwrap_or(usize::MAX)
            })
            .collect();
        found.sort_unstable();
        found
    }
}

/// The value of a sorted list below which `tenths` of ten lie.
fn quantile<T: Copy>(sorted: &[T], tenths: usize) -> Option<T> {
    sorted
        .get((sorted.len() * tenths / 10).min(sorted.len().checked_sub(1)?))
        .copied()
}

/// One past night: what was known then and what came.
struct Night {
    now: i64,
    past: Vec<Change>,
    came: [Option<f64>; 2],
}

/// What really grew in the `days` after `now`, if measured so far.
#[allow(clippy::cast_precision_loss)]
fn actual(changes: &[Change], now: i64, days: usize) -> Option<f64> {
    let wanted = days as f64 * DAY;
    let (mut bytes, mut seconds) = (0.0, 0.0);
    for c in &changes[changes.partition_point(|c| c.end <= now)..] {
        bytes += c.bytes as f64;
        seconds += c.seconds as f64;
        if seconds >= wanted {
            return Some(bytes * wanted / seconds);
        }
    }
    None
}

/// The past nights that can be judged, each with only what was known then,
/// cleanups included (V-591).
fn nights(points: &[Point]) -> Vec<Night> {
    let all = changes(points);
    let mut found: Vec<Night> = (1..points.len())
        .rev()
        .filter_map(|k| {
            let now = points[k].time;
            let came = AHEAD.map(|days| actual(&all, now, days));
            came[0]?;
            Some((k, now, came))
        })
        .take(REPLAYED)
        .filter_map(|(k, now, came)| {
            let past = changes(&points[..=k]);
            (span(&past) >= MIN_SPAN).then_some(Night { now, past, came })
        })
        .collect();
    found.reverse();
    found
}

/// How far a forecast was off, to choose by. Too little growth said counts
/// double: a disk that is full sooner than announced is the worse surprise.
/// The page shows the miss counted alike (V-593).
fn weighted(said: f64, came: f64) -> f64 {
    if came > said {
        2.0 * (came - said)
    } else {
        said - came
    }
}

/// The pace in bytes a second that `method` would have said.
fn pace(changes: &[Change], now: i64, method: Method, half_life: u16) -> Option<f64> {
    match method {
        Method::Average => Some(average(changes, now, half_life).0),
        Method::TheilSen => theil_sen(changes),
    }
}

#[allow(clippy::cast_precision_loss)]
fn replay(nights: &[Night], method: Method, half_life: u16) -> Option<Score> {
    let (mut off, mut missed, mut inside) = ([0.0; 2], 0.0, 0.0);
    let (mut judged, mut counted) = ([0_u16; 2], 0_usize);
    for night in nights {
        let Some(by) = pace(&night.past, night.now, method, half_life) else {
            continue;
        };
        let sums =
            Futures::new(&night.past, night.now, half_life).sums(by * DAY, REPLAY_RUNS, true);
        counted += 1;
        for (i, days) in AHEAD.into_iter().enumerate() {
            let Some(came) = night.came[i] else {
                continue;
            };
            let said = by * days as f64 * DAY;
            off[i] += weighted(said, came);
            missed += (came - said).abs();
            let bound = quantile(&sums[i], 9).unwrap_or(0.0);
            inside += f64::from(u8::from(came <= bound + 0.5));
            judged[i] += 1;
        }
    }
    let said = f64::from(judged[0]) + f64::from(judged[1]);
    (said > 0.0).then(|| Score {
        weighted: [0, 1].map(|i| off[i] / f64::from(judged[i].max(1))),
        missed: missed / said,
        inside: inside / said,
        judged,
        nights: counted,
    })
}

/// How a score compares with `usual` (1 is equal, less is better): each
/// horizon on its own, then the mean of both (V-577).
fn against(score: &Score, usual: &Score) -> f64 {
    let ratios: Vec<f64> = (0..2)
        .filter(|i| score.judged[*i] > 0 && usual.judged[*i] > 0)
        .map(|i| {
            let (is, was) = (score.weighted[i], usual.weighted[i]);
            if was > 0.5 {
                is / was
            } else if is > 0.5 {
                f64::INFINITY
            } else {
                1.0
            }
        })
        .collect();
    #[allow(clippy::cast_precision_loss)]
    let count = ratios.len() as f64;
    ratios.iter().sum::<f64>() / count
}

/// The half-life that missed least; the usual one stays unless another is
/// clearly better.
fn half_life(nights: &[Night]) -> (u16, Option<Score>) {
    let Some(usual) = replay(nights, Method::Average, USUAL) else {
        return (USUAL, None);
    };
    HALF_LIVES
        .into_iter()
        .filter(|h| *h != USUAL)
        .filter_map(|h| Some((h, replay(nights, Method::Average, h)?)))
        .filter(|(_, s)| s.nights >= JUDGED_FROM)
        .map(|(h, s)| (against(&s, &usual), h, s))
        .filter(|(ratio, ..)| *ratio < 0.9)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or((USUAL, Some(usual)), |(_, h, s)| (h, Some(s)))
}

/// How the mean miss moved: for every replayed night its time and the mean of
/// all nights up to it, in bytes.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn course(nights: &[Night], method: Method, half_life: u16) -> Vec<(i64, i64)> {
    let (mut missed, mut said, mut found) = (0.0, 0.0, Vec::new());
    for night in nights {
        let Some(by) = pace(&night.past, night.now, method, half_life) else {
            continue;
        };
        for (i, days) in AHEAD.into_iter().enumerate() {
            if let Some(came) = night.came[i] {
                missed += (came - by * days as f64 * DAY).abs();
                said += 1.0;
            }
        }
        if said > 0.0 {
            found.push((night.now, (missed / said).round() as i64));
        }
    }
    found
}

/// For each of `ways` how its mean miss moved, night by night.
pub(super) fn courses(points: &[Point], ways: &[Way]) -> Vec<Vec<(i64, i64)>> {
    let nights = nights(points);
    ways.iter()
        .map(|way| course(&nights, way.method, way.half_life))
        .collect()
}

/// The days until `free` bytes are taken at `by` bytes a second.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn days_of(free: i64, by: f64) -> Option<i64> {
    let days = free as f64 / by / DAY;
    (by > 0.0 && (0.0..=MAX_DAYS).contains(&days)).then(|| (days + 1e-6).trunc() as i64)
}

fn drawn_days(sorted: &[usize], tenths: usize) -> Option<i64> {
    quantile(sorted, tenths)
        .filter(|d| *d <= HORIZON)
        .and_then(|d| i64::try_from(d).ok())
}

/// The days until `free` bytes are taken at `by` bytes a second, with the
/// drawn ones of the worst and the best case of 10 around it.
#[allow(clippy::cast_precision_loss)]
fn until(futures: &mut Futures, by: f64, free: i64) -> (Until, Option<i64>) {
    let days = days_of(free, by);
    if free <= 0 {
        return (
            Until {
                days: Some(0),
                at_least: Some(0),
            },
            Some(0),
        );
    }
    let drawn = futures.until(by * DAY, free as f64);
    // The number lies between the bounds, however skewed the draws are.
    let at_least = drawn_days(&drawn, 1).map(|d| days.map_or(d, |n| d.min(n)));
    let at_most = drawn_days(&drawn, 9).map(|d| days.map_or(d, |n| d.max(n)));
    (Until { days, at_least }, at_most)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn way(
    changes: &[Change],
    now: i64,
    free: i64,
    method: Method,
    half_life: u16,
    score: Option<Score>,
) -> Way {
    let by = pace(changes, now, method, half_life);
    let mut futures = Futures::new(changes, now, half_life);
    let (full, at_most) = by.map_or((Until::default(), None), |by| until(&mut futures, by, free));
    let typical = (method == Method::Average)
        .then(|| {
            let month = futures.sums(by.unwrap_or(0.0) * DAY, RUNS, false);
            quantile(&month[1], 5)
        })
        .flatten()
        .map(|bytes| bytes.round() as i64);
    Way {
        method,
        days: full.days,
        at_least: full.at_least,
        at_most,
        per_day: (by.unwrap_or(0.0) * DAY).round() as i64,
        typical,
        half_life,
        missed: score.map(|s| s.missed.round() as i64),
        inside: score.map(|s| (s.inside * 100.0).round() as u8),
        judged: score.map_or([0; 2], |s| s.judged),
    }
}

/// What the average and Theil-Sen say a day of the sizes `points` (time,
/// bytes) of one service (V-533), with the half-life of its disk (V-586) and
/// cleanups as on a disk. None with less than 2 days of data.
pub(crate) fn per_day(points: &[(i64, i64)], half_life: u16) -> Option<[i64; 2]> {
    let points: Vec<Point> = points
        .iter()
        .map(|(time, used)| Point {
            time: *time,
            used: *used,
            ..Point::default()
        })
        .collect();
    let changes = changes(&points);
    if span(&changes) < 2 * DAY_SECONDS {
        return None;
    }
    let now = changes.last()?.end;
    #[allow(clippy::cast_possible_truncation)]
    let found = [
        average(&changes, now, half_life).0,
        theil_sen(&changes).unwrap_or(0.0),
    ]
    .map(|by| (by * DAY).round() as i64);
    Some(found)
}

/// Both ways, the average first, which is the one used (V-617); and when
/// `to_mark` bytes are taken at its pace.
pub(super) fn ways(points: &[Point], now: i64, free: i64, to_mark: i64) -> ([Way; 2], Until) {
    let changes = changes(points);
    let nights = nights(points);
    let (chosen, score) = half_life(&nights);
    let used = way(&changes, now, free, Method::Average, chosen, score);
    // No weights of its own: its bounds are drawn like those of the usual.
    let other = way(
        &changes,
        now,
        free,
        Method::TheilSen,
        USUAL,
        replay(&nights, Method::TheilSen, USUAL),
    );
    let mark = until(
        &mut Futures::new(&changes, now, chosen),
        average(&changes, now, chosen).0,
        to_mark,
    )
    .0;
    ([used, other], mark)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const GB: i64 = 1_000_000_000;

    /// One measurement a night, the newest at [`NOW`], from what each added.
    fn measured(added: impl Iterator<Item = i64>) -> Vec<Point> {
        let added: Vec<i64> = added.collect();
        let count = i64::try_from(added.len()).unwrap();
        let mut used = 1000 * GB;
        let mut found = vec![Point {
            time: NOW - count * DAY_SECONDS,
            used,
            ..Point::default()
        }];
        for (bytes, night) in added.into_iter().zip(1..) {
            used += bytes;
            found.push(Point {
                time: NOW - (count - night) * DAY_SECONDS,
                used,
                ..Point::default()
            });
        }
        found
    }

    #[test]
    fn steady_growth_is_said_alike_by_both_ways() {
        let (found, mark) = ways(&measured((0..100).map(|_| GB)), NOW, 50 * GB, 40 * GB);
        for way in found {
            assert_eq!((way.days, way.per_day), (Some(50), GB), "{way:?}");
            assert_eq!((way.at_least, way.at_most), (Some(50), Some(50)), "{way:?}");
            assert_eq!((way.missed, way.inside), (Some(0), Some(100)), "{way:?}");
            assert_eq!(way.judged, [87, 64], "{way:?}");
        }
        assert_eq!((found[0].half_life, found[0].typical), (90, Some(30 * GB)));
        assert_eq!((mark.days, mark.at_least), (Some(40), Some(40)));
    }

    #[test]
    fn a_rare_upload_gives_the_same_answer_twice_and_a_spread() {
        let history = measured((0..100).map(|n| if n % 10 == 0 { 20 * GB } else { 0 }));
        let first = ways(&history, NOW, 100 * GB, 100 * GB);
        assert_eq!(first, ways(&history, NOW, 100 * GB, 100 * GB));
        let average = first.0[0];
        assert!(
            average.at_least < average.days && average.days < average.at_most,
            "{average:?}"
        );
    }

    #[test]
    fn a_bound_counts_how_little_is_known() {
        // Ten days, half with an upload: the pace itself is in doubt.
        let history = measured((0..10).map(|n| if n % 2 == 0 { 2 * GB } else { 0 }));
        let way = ways(&history, NOW, 500 * GB, 500 * GB).0[0];
        // About 1 GB a day, the newer days counting a little more.
        assert!((480..520).contains(&way.days.unwrap()), "{way:?}");
        assert!(
            way.at_least.unwrap() < 400 && way.at_most.unwrap() > 650,
            "{way:?}"
        );
    }

    #[test]
    fn a_recurring_cleanup_is_part_of_the_growth() {
        // 2 GB a day, every 30 days 60 GB away: the disk never fills.
        let history = measured((1..=300).map(|n| if n % 30 == 0 { -58 * GB } else { 2 * GB }));
        let found = ways(&history, NOW, 100 * GB, 100 * GB).0[0];
        assert!(found.per_day.abs() < GB / 5, "{found:?}");
        // Until it came a second time it was taken for a one-off.
        assert_eq!(
            changes(&history[..40]).iter().map(|c| c.bytes).min(),
            Some(2 * GB)
        );
    }

    #[test]
    fn a_single_large_cleanup_is_left_out() {
        let history = measured((1..=100).map(|n| if n == 50 { -40 * GB } else { GB }));
        let found = changes(&history);
        assert_eq!(found.len(), 99);
        assert!(found.iter().all(|c| c.bytes >= 0), "{found:?}");
    }

    #[test]
    fn another_file_system_is_a_swap_whatever_its_size() {
        let point = |time, used, disk: &str| Point {
            time,
            used,
            total: 1000,
            disk: Some(disk.to_owned()),
        };
        let history = [point(1, 10, "a"), point(2, 20, "a"), point(3, 900, "b")];
        assert_eq!(changes(&history).len(), 1);
        // The same file system, grown: no swap.
        let mut grown = point(3, 30, "a");
        grown.total = 2000;
        let history = [point(1, 10, "a"), point(2, 20, "a"), grown];
        assert_eq!(changes(&history).len(), 2);
    }

    #[test]
    fn days_are_whole_however_the_measurements_lie() {
        let change = |end, seconds, bytes| Change {
            end,
            seconds,
            bytes,
        };
        // Two days in one measurement, then two of half a day each.
        let found = daily(&[
            change(2 * DAY_SECONDS, 2 * DAY_SECONDS, 20),
            change(2 * DAY_SECONDS + 43_200, 43_200, 0),
            change(3 * DAY_SECONDS, 43_200, 6),
        ]);
        let bytes: Vec<f64> = found.iter().map(|d| d.0).collect();
        assert_eq!(bytes, [10.0, 10.0, 6.0]);
    }

    #[test]
    fn a_service_grows_a_day_and_its_cleanup_is_left_out() {
        let points: Vec<(i64, i64)> = (0..30)
            .map(|n| (n * 86_400, if n < 15 { 100 + n } else { n } * GB))
            .collect();
        assert_eq!(per_day(&points, USUAL), Some([GB, GB]));
        assert_eq!(per_day(&points[..2], USUAL), None);
    }

    #[test]
    #[allow(clippy::float_cmp)] // whole numbers
    fn too_little_growth_said_counts_double_when_choosing() {
        assert_eq!((weighted(10.0, 15.0), weighted(15.0, 10.0)), (10.0, 5.0));
    }

    #[test]
    fn without_growth_no_way_names_a_date() {
        let (found, _) = ways(&measured((0..30).map(|_| 0)), NOW, GB, GB);
        assert_eq!(found.map(|w| w.days), [None, None]);
    }
}
