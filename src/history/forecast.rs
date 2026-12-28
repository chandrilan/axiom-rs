//! Two ways to say how a disk fills (V-523, V-531), and which of them came
//! closer so far. Both work on the changes between the nightly measurements.
//!
//! The average divides all bytes added by all time passed. The simulation
//! draws the coming days from the measured ones, many times over, and says
//! what happened in the middle case and in 9 of 10. In both an older change
//! counts less. Every past night is replayed with what was known then, and
//! the way that missed by less is shown.
//!
//! Theil-Sen (V-532), the median growth between all pairs of nights a week
//! apart, is replayed and listed for comparison only: growth that comes
//! rarely looks like outliers to it.

use serde::{Deserialize, Serialize};

const DAY: f64 = 86_400.0;
/// What rose this shortly before a drop was only there for a while.
const PASSING: i64 = 14 * 86_400;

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

/// The half-lives tried, in days; the second one is the usual.
const HALF_LIVES: [u16; 4] = [30, 90, 180, 365];
const USUAL: usize = 1;
/// The last days the surge of the average looks at.
const RECENT: i64 = 30 * 86_400;
/// Fewer seconds of data: no own say for the last 30 days, no replay.
const MIN_SPAN: i64 = 7 * 86_400;
/// How far the replay looks ahead, in days.
const AHEAD: [usize; 2] = [7, 30];
/// So many past nights are replayed at most.
const REPLAYED: usize = 180;
/// Fewer replayed nights: the average stays.
const JUDGED_FROM: usize = 14;
/// Simulated futures for the number shown and for one replayed night.
const RUNS: usize = 1000;
const REPLAY_RUNS: usize = 200;
/// The simulation ends here: later is "more than ten years".
const HORIZON: usize = 3650;
/// The forecast is a whole number of at most nine digits.
const MAX_DAYS: f64 = 999_999_999.0;

/// The change between two measurements.
#[derive(Clone, Copy, Debug)]
pub(super) struct Change {
    pub end: i64,
    pub seconds: i64,
    pub bytes: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    Average,
    Simulation,
    /// Listed only, never chosen.
    TheilSen,
}

/// What one way says and how well it did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Way {
    pub method: Method,
    /// Days until full; none without growth.
    pub days: Option<i64>,
    /// The fewest and most days the scatter allows.
    pub at_least: Option<i64>,
    pub at_most: Option<i64>,
    pub per_day: i64,
    pub half_life: u16,
    /// By how many bytes the replayed forecasts missed on average, too
    /// little counted twice.
    pub missed: Option<i64>,
    /// In how many percent of the replayed forecasts the disk did not grow
    /// more than the careful bound said.
    pub inside: Option<u8>,
}

/// Growth a second ahead: the number and the careful bound.
#[derive(Clone, Copy)]
struct Rate {
    by: f64,
    high: f64,
    low: f64,
}

#[derive(Clone, Copy)]
struct Score {
    missed: f64,
    inside: f64,
    nights: usize,
}

fn span(changes: &[Change]) -> i64 {
    changes.iter().map(|c| c.seconds).sum()
}

#[allow(clippy::cast_precision_loss)]
fn decay(change: &Change, now: i64, half_life: u16) -> f64 {
    0.5_f64.powf((now - change.end).max(0) as f64 / (f64::from(half_life) * DAY))
}

/// The growth in bytes a second with its standard error: all bytes added by
/// all time passed, each change weighted by `weight`.
#[allow(clippy::cast_precision_loss)]
fn growth(changes: &[Change], weight: impl Fn(&Change) -> f64) -> (f64, f64) {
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

/// The average, or the surge of the last 30 days if that ends sooner.
fn average(changes: &[Change], now: i64, half_life: u16) -> Rate {
    let (mut by, error) = growth(changes, |c| decay(c, now, half_life));
    let recent: Vec<Change> = changes
        .iter()
        .copied()
        .filter(|c| c.end - c.seconds >= now - RECENT)
        .collect();
    if span(&recent) >= MIN_SPAN {
        by = by.max(growth(&recent, |_| 1.0).0);
    }
    Rate {
        by,
        high: by + 2.0 * error,
        low: by - 2.0 * error,
    }
}

/// Theil-Sen: the growth between all pairs of nights at least a week apart,
/// of the last year; the median, and the tenth on either side. None with
/// less than a week of data.
#[allow(clippy::cast_precision_loss)]
fn theil_sen(changes: &[Change]) -> Option<Rate> {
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
    let last = slopes.len().checked_sub(1)?;
    let mut tenth = |n: usize| {
        let at = (slopes.len() * n / 10).min(last);
        *slopes.select_nth_unstable_by(at, f64::total_cmp).1
    };
    Some(Rate {
        low: tenth(1),
        by: tenth(5),
        high: tenth(9),
    })
}

/// The measured days to draw from: a small generator of its own, so that the
/// same data gives the same answer.
struct Days {
    /// The bytes of each measured day and the weights added up to it.
    all: Vec<(f64, f64)>,
    state: u64,
}

impl Days {
    #[allow(clippy::cast_precision_loss)]
    fn new(changes: &[Change], now: i64, half_life: u16) -> Self {
        let mut sum = 0.0;
        let all = changes
            .iter()
            .map(|c| {
                sum += decay(c, now, half_life) * c.seconds as f64;
                (c.bytes as f64 * DAY / c.seconds as f64, sum)
            })
            .collect();
        Self {
            all,
            state: (now.unsigned_abs() / 86_400) ^ 0x9E37_79B9_7F4A_7C15,
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn draw(&mut self) -> f64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        let total = self.all.last().map_or(0.0, |d| d.1);
        let at = (self.state >> 11) as f64 / (1_u64 << 53) as f64 * total;
        let found = self.all.partition_point(|d| d.1 <= at);
        self.all
            .get(found.min(self.all.len().saturating_sub(1)))
            .map_or(0.0, |d| d.0)
    }

    /// What `runs` futures add in [`AHEAD`] days, sorted.
    fn sums(&mut self, runs: usize) -> [Vec<f64>; 2] {
        let mut found = [Vec::with_capacity(runs), Vec::with_capacity(runs)];
        for _ in 0..runs {
            let mut sum = 0.0;
            for day in 1..=AHEAD[1] {
                sum += self.draw();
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

    /// The days until `free` bytes are taken, in `runs` futures, sorted.
    fn until_full(&mut self, free: f64, runs: usize) -> Vec<usize> {
        let mut found: Vec<usize> = (0..runs)
            .map(|_| {
                let mut sum = 0.0;
                (1..=HORIZON)
                    .find(|_| {
                        sum += self.draw();
                        sum >= free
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

/// What really grew in the `days` after `changes[..known]`, if measured so
/// far.
#[allow(clippy::cast_precision_loss)]
fn actual(changes: &[Change], known: usize, days: usize) -> Option<f64> {
    let wanted = days as f64 * DAY;
    let (mut bytes, mut seconds) = (0.0, 0.0);
    for c in &changes[known..] {
        bytes += c.bytes as f64;
        seconds += c.seconds as f64;
        if seconds >= wanted {
            return Some(bytes * wanted / seconds);
        }
    }
    None
}

/// How far a forecast was off. Too little growth said counts double: a disk
/// that is full sooner than announced is the worse surprise.
///
/// The bias this brings, on purpose: the best score no longer goes to the
/// number that is right in the middle case, but to one that growth stays
/// below in two of three cases. Ways that say the middle case (simulation,
/// Theil-Sen) look worse than they are next to one that says more, such as
/// the average with its surge.
fn miss(said: f64, came: f64) -> f64 {
    if came > said {
        2.0 * (came - said)
    } else {
        said - came
    }
}

/// Replays the past nights with what was known then; `judged` hears of each
/// night what its forecasts missed, how many of its bounds held and how many
/// could be compared.
#[allow(clippy::cast_precision_loss)]
fn each_night(
    changes: &[Change],
    method: Method,
    half_life: u16,
    mut judged: impl FnMut(i64, f64, f64, f64),
) -> usize {
    let nights: Vec<usize> = (1..changes.len())
        .filter(|k| span(&changes[..*k]) >= MIN_SPAN && actual(changes, *k, AHEAD[0]).is_some())
        .collect();
    let nights = &nights[nights.len().saturating_sub(REPLAYED)..];
    for &known in nights {
        let (past, now) = (&changes[..known], changes[known - 1].end);
        // For each horizon the number and the careful bound.
        let forecast: [(f64, f64); 2] = match method {
            Method::TheilSen => {
                let Some(rate) = theil_sen(past) else {
                    continue;
                };
                AHEAD.map(|days| (rate.by * days as f64 * DAY, rate.high * days as f64 * DAY))
            }
            Method::Average => {
                let rate = average(past, now, half_life);
                AHEAD.map(|days| (rate.by * days as f64 * DAY, rate.high * days as f64 * DAY))
            }
            Method::Simulation => {
                let sums = Days::new(past, now, half_life).sums(REPLAY_RUNS);
                sums.map(|list| {
                    (
                        quantile(&list, 5).unwrap_or(0.0),
                        quantile(&list, 9).unwrap_or(0.0),
                    )
                })
            }
        };
        let (mut missed, mut inside, mut said) = (0.0, 0.0, 0.0);
        for (days, (number, bound)) in AHEAD.into_iter().zip(forecast) {
            if let Some(came) = actual(changes, known, days) {
                missed += miss(number, came);
                // Half a byte: sums of the same numbers differ in the last bit.
                inside += f64::from(u8::from(came <= bound + 0.5));
                said += 1.0;
            }
        }
        judged(now, missed, inside, said);
    }
    nights.len()
}

fn replay(changes: &[Change], method: Method, half_life: u16) -> Option<Score> {
    let (mut missed, mut inside, mut said) = (0.0, 0.0, 0.0);
    let nights = each_night(changes, method, half_life, |_, miss, held, of| {
        missed += miss;
        inside += held;
        said += of;
    });
    (said > 0.0).then(|| Score {
        missed: missed / said,
        inside: inside / said,
        nights,
    })
}

/// How the mean miss moved: for every replayed night its time and the mean of
/// all nights up to it, in bytes.
#[allow(clippy::cast_possible_truncation)]
pub(super) fn course(changes: &[Change], method: Method, half_life: u16) -> Vec<(i64, i64)> {
    let (mut missed, mut said, mut found) = (0.0, 0.0, Vec::new());
    each_night(changes, method, half_life, |end, miss, _, of| {
        missed += miss;
        said += of;
        if said > 0.0 {
            found.push((end, (missed / said).round() as i64));
        }
    });
    found
}

/// The half-life that missed least; the usual one stays unless another is
/// clearly better.
fn half_life(changes: &[Change], method: Method) -> (u16, Option<Score>) {
    let scores = HALF_LIVES.map(|h| replay(changes, method, h));
    let usual = (HALF_LIVES[USUAL], scores[USUAL]);
    let Some(score) = scores[USUAL] else {
        return usual;
    };
    HALF_LIVES
        .into_iter()
        .zip(scores)
        .filter_map(|(h, s)| Some((h, s?)))
        .filter(|(_, s)| s.nights >= JUDGED_FROM && s.missed < score.missed * 0.9)
        .min_by(|a, b| a.1.missed.total_cmp(&b.1.missed))
        .map_or(usual, |(h, s)| (h, Some(s)))
}

/// The days until `free` bytes are taken at `by` bytes a second.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn days_of(free: i64, by: f64) -> Option<i64> {
    let days = free as f64 / by / DAY;
    (by > 0.0 && (0.0..=MAX_DAYS).contains(&days)).then(|| (days + 1e-6).trunc() as i64)
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]
fn way(changes: &[Change], now: i64, free: i64, method: Method) -> Way {
    let (half_life, score) = if method == Method::TheilSen {
        // No weights: it looks at the last year.
        (365, replay(changes, method, 365))
    } else {
        half_life(changes, method)
    };
    let (days, at_least, at_most, per_day) = match method {
        Method::TheilSen => theil_sen(changes).map_or((None, None, None, 0.0), |rate| {
            (
                days_of(free, rate.by),
                days_of(free, rate.high),
                days_of(free, rate.low),
                rate.by * DAY,
            )
        }),
        Method::Average => {
            let rate = average(changes, now, half_life);
            (
                days_of(free, rate.by),
                days_of(free, rate.high),
                days_of(free, rate.low),
                rate.by * DAY,
            )
        }
        Method::Simulation => {
            let mut drawn = Days::new(changes, now, half_life);
            let full = drawn.until_full(free.max(0) as f64, RUNS);
            let of = |tenths| {
                quantile(&full, tenths)
                    .filter(|d| *d <= HORIZON)
                    .map(|d| d as i64)
            };
            let month = drawn.sums(RUNS)[1].clone();
            let per_day = quantile(&month, 5).unwrap_or(0.0) / AHEAD[1] as f64;
            (of(5), of(1), of(9), per_day)
        }
    };
    Way {
        method,
        days,
        at_least,
        at_most,
        per_day: per_day.round() as i64,
        half_life,
        missed: score.map(|s| s.missed.round() as i64),
        inside: score.map(|s| (s.inside * 100.0).round() as u8),
    }
}

/// What each way says a day of the sizes `points` (time, bytes) of one
/// service (V-533): a fall of more than 10 % is a cleanup and left out. None
/// with less than 2 days of data. No replay: the way in use is chosen for
/// the disk as a whole.
pub(crate) fn per_day(points: &[(i64, i64)]) -> Option<[i64; 3]> {
    let mut changes: Vec<Change> = Vec::new();
    for pair in points.windows(2) {
        let ((from, was), (end, is)) = (pair[0], pair[1]);
        #[allow(clippy::cast_precision_loss)]
        let cleanup = (is as f64) < was as f64 * 0.9;
        if cleanup {
            take_back(&mut changes, end, was - is);
        } else if end > from {
            changes.push(Change {
                end,
                seconds: end - from,
                bytes: is - was,
            });
        }
    }
    if span(&changes) < 2 * 86_400 {
        return None;
    }
    let now = changes.last()?.end;
    let month = Days::new(&changes, now, HALF_LIVES[USUAL]).sums(RUNS)[1].clone();
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let found = [
        average(&changes, now, HALF_LIVES[USUAL]).by * DAY,
        quantile(&month, 5).unwrap_or(0.0) / AHEAD[1] as f64,
        theil_sen(&changes).map_or(0.0, |rate| rate.by * DAY),
    ]
    .map(|by| by.round() as i64);
    Some(found)
}

/// All ways, the average first, and which one to show: the simulation only
/// after a clear lead over enough replayed nights.
#[allow(clippy::cast_precision_loss)]
pub(super) fn ways(changes: &[Change], now: i64, free: i64) -> ([Way; 3], usize) {
    let found =
        [Method::Average, Method::Simulation, Method::TheilSen].map(|m| way(changes, now, free, m));
    let judged = changes.len() > JUDGED_FROM + 7;
    let better = match (found[0].missed, found[1].missed) {
        (Some(average), Some(simulation)) => judged && (simulation as f64) < average as f64 * 0.8,
        _ => false,
    };
    (found, usize::from(better))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const GB: i64 = 1_000_000_000;

    /// One change a night, the newest ending at [`NOW`].
    fn nights(added: impl Iterator<Item = i64>) -> Vec<Change> {
        let added: Vec<i64> = added.collect();
        let count = i64::try_from(added.len()).unwrap();
        added
            .into_iter()
            .zip(1..)
            .map(|(bytes, night)| Change {
                end: NOW - (count - night) * 86_400,
                seconds: 86_400,
                bytes,
            })
            .collect()
    }

    #[test]
    fn steady_growth_is_said_alike_and_the_average_stays() {
        let (found, used) = ways(&nights((0..100).map(|_| GB)), NOW, 50 * GB);
        assert_eq!(used, 0);
        for way in found {
            assert_eq!((way.days, way.per_day), (Some(50), GB), "{way:?}");
            assert_eq!((way.missed, way.inside), (Some(0), Some(100)), "{way:?}");
        }
    }

    #[test]
    fn a_simulation_gives_the_same_answer_twice_and_a_spread() {
        let history = nights((0..100).map(|n| if n % 10 == 0 { 20 * GB } else { 0 }));
        let first = ways(&history, NOW, 100 * GB);
        assert_eq!(first, ways(&history, NOW, 100 * GB));
        let simulation = first.0[1];
        assert!(
            simulation.at_least < simulation.days && simulation.days < simulation.at_most,
            "{simulation:?}"
        );
    }

    #[test]
    fn a_service_grows_a_day_and_its_cleanup_is_left_out() {
        let points: Vec<(i64, i64)> = (0..30)
            .map(|n| (n * 86_400, if n < 15 { 100 + n } else { n } * GB))
            .collect();
        assert_eq!(per_day(&points), Some([GB, GB, GB]));
        assert_eq!(per_day(&points[..2]), None);
    }

    #[test]
    #[allow(clippy::float_cmp)] // whole numbers
    fn too_little_growth_said_counts_double() {
        assert_eq!((miss(10.0, 15.0), miss(15.0, 10.0)), (10.0, 5.0));
    }

    #[test]
    fn without_growth_no_way_names_a_date() {
        let (found, _) = ways(&nights((0..30).map(|_| 0)), NOW, GB);
        assert_eq!(found.map(|w| w.days), [None, None, None]);
    }

    /// The first comparison (V-531): by how much each way misses what grows
    /// in the next 30 nights. `--nocapture` prints the table in DECISIONS.
    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn the_three_ways_on_example_histories() {
        type Example = (&'static str, fn(i64) -> i64);
        let examples: [Example; 4] = [
            ("steady", |n| GB + (n % 3 - 1) * GB / 5),
            ("in bursts", |n| if n % 20 == 7 { 20 * GB } else { 0 }),
            ("one big upload", |n| if n == 90 { 200 * GB } else { GB }),
            (
                "small cleanups",
                |n| if n % 15 == 14 { -8 * GB } else { GB },
            ),
        ];
        for (name, of) in examples {
            let history = nights((0..240).map(of));
            let mut missed = [0.0; 3];
            let mut said = 0.0;
            for known in 30..210 {
                let (past, now) = (&history[..known], history[known - 1].end);
                let came = actual(&history, known, 30).unwrap();
                let month = Days::new(past, now, 90).sums(REPLAY_RUNS)[1].clone();
                for (sum, number) in missed.iter_mut().zip([
                    average(past, now, 90).by * 30.0 * DAY,
                    quantile(&month, 5).unwrap(),
                    theil_sen(past).unwrap().by * 30.0 * DAY,
                ]) {
                    *sum += (number - came).abs();
                }
                said += 1.0;
            }
            let [average, simulation, median] = missed.map(|m| m / said / GB as f64);
            println!(
                "{name}: average {average:.1} GB, simulation {simulation:.1} GB, Theil-Sen {median:.1} GB"
            );
        }
    }
}
