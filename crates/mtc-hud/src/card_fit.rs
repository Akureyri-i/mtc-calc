//! The loading cards' text size measured on screen. The templates are drawn at the
//! configuration's table size (`UiLayout::ui_text_px`), which follows the client height and the
//! Windows scaling; the game's own size also depends on more than those (at 150 % a full-screen
//! 2560x1440 client draws its card text about 17 % larger than the table, while taller clients at
//! 150 % match it, and at 100 % a 1920x1080 one about 7 % smaller). So when the cards do not all read (a name that matches no shell of the weapon,
//! or a VEL value that does not read), the same cards are read with templates at other multiples
//! of the table size too, beside the size in use; a multiple that reads more of them than the size
//! in use, on `WINS` reads in a row, is taken. The size in use is never changed to try one out:
//! the cards on the panel only ever come from the best size seen.

/// Multiples of the table size compared, the table's first and nearer ones before farther: on
/// recordings the cards read at 1.17 at 2560x1440 150 %, 1.08 at 2560x1299 200 % and 2560x1440
/// 125 %, 0.93 at 1920x1080 100 %; the reading works within about ±0.03 of the right multiple.
pub const TRIED: [f32; 6] = [1.0, 1.08, 1.17, 0.93, 1.26, 0.86];
/// Reads in a row in which one multiple read more cards than the size in use that make it the
/// size in use.
const WINS: u32 = 2;
/// Reads compared with no multiple doing better before the size in use is kept (a comparison reads
/// the cards five more times, about 0.1 s in all; a better size wins its two reads at once).
const ROUNDS: u32 = 4;
/// Reads in a row with every card read at the size in use that settle it.
const GOOD: u32 = 2;

fn same(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.005
}

#[derive(Debug, Default)]
pub struct CardTextFit {
    /// The multiple the templates in use are drawn at.
    current: f32,
    settled: bool,
    good: u32,
    rounds: u32,
    /// The multiple that read more cards than the size in use, and on how many reads in a row.
    leader: Option<(f32, u32)>,
    /// A read with cards left unread came with no other multiple to compare (not drawn yet).
    wants_others: bool,
}

/// One read of the cards: how many there are, how many read (a name matching a shell of the
/// weapon and its VEL value) at the size in use, and at each other multiple compared.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardHealth {
    pub cards: usize,
    pub read: usize,
    pub others: Vec<(f32, usize)>,
}

impl CardHealth {
    /// For the log: "1 of 2 cards read; at 1.08 times 0, at 1.17 times 2, ...".
    pub fn describe(&self) -> String {
        let others: Vec<String> = self.others.iter().map(|(m, n)| format!("at {m:.2} times {n}")).collect();
        let others = if others.is_empty() { String::new() } else { format!("; {}", others.join(", ")) };
        format!("{} of {} cards read{others}", self.read, self.cards)
    }
}

impl CardTextFit {
    /// A configuration, starting from the multiple remembered for it (1: the table's). With
    /// `MTC_NO_CARD_FIT` set (development) the size stays at it: nothing is compared.
    pub fn reset(&mut self, start: f32) {
        let off = std::env::var_os("MTC_NO_CARD_FIT").is_some();
        *self = Self { current: start, settled: off || !same(start, 1.0), ..Self::default() };
    }

    /// The multiple to draw the templates in use at.
    pub fn factor(&self) -> f32 {
        if self.current > 0.0 { self.current } else { 1.0 }
    }

    /// The size is not decided yet: cards that do not read are read again, with the other
    /// multiples beside.
    pub fn deciding(&self) -> bool {
        !self.settled
    }

    /// The multiples to compare with the size in use, once a read left cards unread.
    pub fn others_wanted(&self) -> Option<Vec<f32>> {
        (self.wants_others && !self.settled).then(|| TRIED.iter().copied().filter(|&m| !same(m, self.factor())).collect())
    }

    /// A read of the cards. The multiple to draw the templates in use at, when it changes.
    pub fn note(&mut self, h: &CardHealth) -> Option<f32> {
        if self.settled || h.cards == 0 {
            return None;
        }
        if h.read == h.cards {
            self.leader = None;
            self.good += 1;
            self.settled = self.good >= GOOD;
            return None;
        }
        self.good = 0;
        if h.others.is_empty() {
            self.wants_others = true;
            return None;
        }
        self.rounds += 1;
        // The one that read the most, of several the one listed first in `TRIED`.
        let best = h.others.iter().filter(|o| o.1 > h.read).fold(None::<(f32, usize)>, |b, &o| if b.is_none_or(|b| o.1 > b.1) { Some(o) } else { b });
        self.leader = best.map(|(m, _)| match self.leader {
            Some((l, n)) if same(l, m) => (l, n + 1),
            _ => (m, 1),
        });
        if let Some((m, n)) = self.leader
            && n >= WINS
        {
            self.current = m;
            self.settled = true;
            return Some(m);
        }
        if self.rounds >= ROUNDS {
            self.settled = true;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(cards: usize, read: usize, others: &[(f32, usize)]) -> CardHealth {
        CardHealth { cards, read, others: others.to_vec() }
    }

    #[test]
    fn a_multiple_reading_more_on_two_reads_is_taken() {
        let mut f = CardTextFit::default();
        f.reset(1.0);
        assert_eq!(f.others_wanted(), None);
        assert_eq!(f.note(&read(2, 0, &[])), None);
        assert_eq!(f.others_wanted(), Some(vec![1.08, 1.17, 0.93, 1.26, 0.86]));
        let others = [(1.08, 0), (1.17, 2), (0.93, 0), (1.26, 1), (0.86, 0)];
        assert_eq!(f.note(&read(2, 0, &others)), None, "one read is not enough");
        assert_eq!(f.note(&read(2, 0, &others)), Some(1.17));
        assert_eq!(f.factor(), 1.17);
        assert!(!f.deciding());
    }

    #[test]
    fn the_table_size_reading_every_card_stays() {
        let mut f = CardTextFit::default();
        f.reset(1.0);
        assert_eq!(f.note(&read(3, 3, &[])), None);
        assert_eq!(f.note(&read(3, 3, &[])), None);
        assert!(!f.deciding());
        assert_eq!(f.factor(), 1.0);
        assert_eq!(f.others_wanted(), None);
    }

    #[test]
    fn with_no_multiple_reading_more_the_size_in_use_stays() {
        let mut f = CardTextFit::default();
        f.reset(1.0);
        // A card that reads at no size (a name the data does not have): nothing does better.
        for _ in 0..ROUNDS {
            assert_eq!(f.note(&read(4, 3, &[(1.08, 3), (1.17, 2), (0.93, 1), (1.26, 0), (0.86, 0)])), None);
        }
        assert!(!f.deciding());
        assert_eq!(f.factor(), 1.0);
    }

    #[test]
    fn a_leader_must_lead_on_reads_in_a_row() {
        let mut f = CardTextFit::default();
        f.reset(1.0);
        assert_eq!(f.note(&read(2, 0, &[(1.08, 2), (1.17, 0)])), None);
        assert_eq!(f.note(&read(2, 0, &[(1.08, 0), (1.17, 2)])), None, "another multiple led this time");
        assert_eq!(f.note(&read(2, 0, &[(1.08, 0), (1.17, 2)])), Some(1.17));
    }

    #[test]
    fn a_remembered_size_is_used_at_once() {
        let mut f = CardTextFit::default();
        f.reset(1.17);
        assert_eq!(f.factor(), 1.17);
        assert!(!f.deciding());
        assert_eq!(f.note(&read(2, 0, &[])), None);
    }
}
