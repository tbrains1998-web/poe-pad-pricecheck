//! Helper window model (owner: B4, MEDIUM). PURE: no Windows calls, no I/O, no network (like rare_model.rs).
//! Screens (a stack; the last one shows):
//!   Menu -> QuickPicks -> Result                                (v4.1: 5 common keystones, straight to the price)
//!              QuickPicks "More..." -> WantList -> Result          (keystone: "any seed works" + price + trade link)
//!                                   -> SocketPick (tree) -> EffectPick -> SeedList (notable/effect: best seeds + prices)
//!   Explain (opened alone by hold B on a timeless jewel in game) -> SocketPick (tree) -> back to Explain with
//!   what the seed does near that socket (HelperJob::ExplainSocket)
//! Controller (pad.rs nav gestures, PoE keeps the foreground): R2 tap = Down, L2 tap = Up (SocketPick: next /
//! previous socket), B tap = Press (pick / toggle / press a button row), B hold = Close -> Back on a sub screen,
//! Close on the first screen. RaiseMin / LowerMin (trigger held) = page down / up (10 rows) in lists; on WantList
//! = jump to the next / previous jewel group (same jewel and kind: keystone or effect).
//! One job at a time: `pending` is the job that is out; an answer that does not fit it (or, for seeds, the socket
//! and effects shown now) is dropped. Socket / effect changes are blocked while a job is out.
//! Mouse: Hover(i) = focus row i, Click(i) = focus + Press, Wheel(n) = move focus n rows (+ down), Back = Back.
//! Row / socket indexes for the mouse come from HelperView::hit, same numbering as `focus`.

use crate::jewel::{Conqueror, Explain, Jewel, JewelPrice, SeedHit, SeedPrices, SocketId, Want, WantItem};
use crate::v2types::NavEvent;

/// Rows of the top menu (crafting + map warnings come later).
pub const MENU: [&str; 1] = ["Timeless jewel finder"];
/// Rows moved by RaiseMin / LowerMin.
pub const PAGE: usize = 10;
/// v4.1 QuickPicks rows (short label, keystone name); then one "More..." row = the full WantList.
pub const QUICK_PICKS: [(&str, Conqueror); 5] = [
    ("Ignore attribute requirements", Conqueror::Caspiro),
    ("Armour also stops elemental hits", Conqueror::Maxarius),
    ("Spell damage per power charge", Conqueror::Dominus),
    ("Mana turns into armour", Conqueror::Avarius),
    ("Life leech -> less physical damage", Conqueror::Kaom),
];

/// QuickPicks row `i` as a want row: short label + "Elegant Hubris, Caspiro - any seed works".
pub fn quick_pick(i: usize) -> Option<WantItem> {
    let (label, c) = *QUICK_PICKS.get(i)?;
    Some(WantItem { label: label.into(), detail: format!("{}, {} - any seed works", c.jewel().name(), c.name()), jewel: c.jewel(), want: Want::Keystone(c) })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Screen {
    /// MENU rows.
    #[default]
    Menu,
    /// v4.1 "What do you want?" short list: rows = QUICK_PICKS (Press = keystone Result), then "More..." (WantList).
    QuickPicks,
    /// Full "What do you want?" list: rows = `wants`.
    WantList,
    /// Keystone answer: jewel + name + "any seed works" + `price`; rows = ["Open trade search"], then
    /// "Search again" while the price failed (no trade link and not busy).
    Result,
    /// Tree picture: focus = index into `sockets`; Press = pick that socket (under Explain: ExplainSocket).
    SocketPick,
    /// rows = `effects` (Press toggles), then one "Find best seeds" row.
    EffectPick,
    /// rows = `hits` (with `seed_prices`), then one "Open trade search" row.
    SeedList,
    /// rows = ["Price on trade", "What it does near a socket"] (then "Open trade search" once priced).
    Explain,
}

/// Mouse input, already mapped to a row / socket index by HelperView::hit (app.rs does the mapping).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseEvent {
    Hover(usize),
    Click(usize),
    /// Rows to move: + = down.
    Wheel(i32),
    /// Right click.
    Back,
}

/// Work the app runs on the worker thread (trade / data), answered with `set_result`.
#[derive(Debug, Clone, PartialEq)]
pub enum HelperJob {
    /// Keystone result: cheapest jewel with this name, any seed.
    PriceAnySeed { jewel: Jewel, conqueror: Conqueror },
    /// Best seeds for (legion id, weight) wants in `socket`.
    FindSeeds { jewel: Jewel, socket: SocketId, wants: Vec<(String, f64)> },
    /// Prices for these seeds (best first). conqueror None = any name.
    PriceSeeds { jewel: Jewel, conqueror: Option<Conqueror>, seeds: Vec<u32> },
    /// R1 (C1): what this held jewel's seed does near `socket` (explain::explain with Some(socket)).
    ExplainSocket { info: crate::jewel::JewelInfo, socket: SocketId },
}

/// Worker answer for a HelperJob.
#[derive(Debug, Clone, PartialEq)]
pub enum HelperResult {
    Price(JewelPrice),
    Seeds(Vec<SeedHit>),
    SeedPrices(SeedPrices),
    /// Answer to ExplainSocket.
    Explain(crate::jewel::Explain),
}

/// What the app does after `apply` / `mouse` / `set_result`.
#[derive(Debug, Clone, PartialEq)]
pub enum HelperAction {
    None,
    Redraw,
    /// Run this on the worker (the model already set `busy` + `status`).
    Search(HelperJob),
    /// Open this URL in the browser (ShellExecuteW).
    OpenTrade(String),
    Close,
}

/// State of the helper window (pure data + logic).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HelperModel {
    /// Screen stack; last = shown. Never empty while open.
    pub stack: Vec<Screen>,
    /// Focused row (SocketPick: focused socket index) on the shown screen.
    pub focus: usize,
    /// "What do you want?" rows (search::catalogue).
    pub wants: Vec<WantItem>,
    /// Index into `wants` of the picked row.
    pub picked: Option<usize>,
    /// Sockets in R2/L2 order (TreeData::socket_order).
    pub sockets: Vec<SocketId>,
    /// Picked socket (index into `sockets`).
    pub socket: Option<usize>,
    /// EffectPick rows: effect + on/off (same jewel as the picked want; the picked one starts on).
    pub effects: Vec<(WantItem, bool)>,
    pub hits: Vec<SeedHit>,
    pub seed_prices: Option<SeedPrices>,
    /// Result / Explain price.
    pub price: Option<JewelPrice>,
    pub explain: Option<Explain>,
    /// A job is out (presses that start another job are ignored meanwhile).
    pub busy: bool,
    /// The job that is out (set by `start`, taken by the answer that fits it).
    pub pending: Option<HelperJob>,
    /// Status line ("searching...", errors).
    pub status: String,
    /// League shown small in the title.
    pub league: String,
    /// A quick pick the loaded want list does not have (timeless data missing): Result shows the hint.
    pub data_missing: bool,
}

impl HelperModel {
    /// Opened from the menu hold: stack [Menu].
    pub fn new(wants: Vec<WantItem>, sockets: Vec<SocketId>, league: &str) -> HelperModel {
        HelperModel { stack: vec![Screen::Menu], wants, sockets, league: league.to_string(), ..Default::default() }
    }

    /// Opened from hold B on a timeless jewel: stack [Explain].
    pub fn for_explain(explain: Explain, league: &str) -> HelperModel {
        HelperModel { stack: vec![Screen::Explain], explain: Some(explain), league: league.to_string(), ..Default::default() }
    }

    /// Shown screen (Menu when the stack is empty).
    pub fn screen(&self) -> Screen {
        self.stack.last().copied().unwrap_or_default()
    }

    /// Rows on the shown screen (SocketPick: sockets).
    pub fn row_count(&self) -> usize {
        match self.screen() {
            Screen::Menu => MENU.len(),
            Screen::QuickPicks => QUICK_PICKS.len() + 1,
            Screen::WantList => self.wants.len(),
            Screen::Result => 1 + self.price_failed() as usize,
            Screen::SocketPick => self.sockets.len(),
            Screen::EffectPick => self.effects.len() + 1,
            Screen::SeedList => self.hits.len() + 1,
            Screen::Explain => 2 + self.seed_prices.as_ref().is_some_and(|p| p.url.is_some()) as usize,
        }
    }

    /// Result screen: the keystone price search gave no trade link (error / trade busy / never ran).
    pub fn price_failed(&self) -> bool {
        !self.busy && self.price.as_ref().is_none_or(|p| p.url.is_none())
    }

    /// The SocketPick shown picks a socket for the held jewel (under Explain), not for the finder.
    pub fn explaining(&self) -> bool {
        self.stack.first() == Some(&Screen::Explain)
    }

    pub fn apply(&mut self, ev: NavEvent) -> HelperAction {
        match ev {
            NavEvent::Down => self.move_focus(1),
            NavEvent::Up => self.move_focus(-1),
            NavEvent::RaiseMin if self.screen() == Screen::WantList => self.jump_group(true),
            NavEvent::LowerMin if self.screen() == Screen::WantList => self.jump_group(false),
            NavEvent::RaiseMin => self.move_focus(PAGE as i32),
            NavEvent::LowerMin => self.move_focus(-(PAGE as i32)),
            NavEvent::Press => self.press(),
            NavEvent::Close => self.back(),
        }
    }

    pub fn mouse(&mut self, ev: MouseEvent) -> HelperAction {
        match ev {
            MouseEvent::Hover(i) if i < self.row_count() && i != self.focus => {
                self.focus = i;
                HelperAction::Redraw
            }
            MouseEvent::Hover(_) => HelperAction::None,
            MouseEvent::Click(i) if i < self.row_count() => {
                let moved = i != self.focus;
                self.focus = i;
                match self.press() {
                    HelperAction::None if moved => HelperAction::Redraw,
                    a => a,
                }
            }
            MouseEvent::Click(_) => HelperAction::None,
            MouseEvent::Wheel(n) => self.move_focus(n),
            MouseEvent::Back => self.back(),
        }
    }

    /// Worker answer: store it, clear `busy`; may chain (Seeds -> Search(PriceSeeds) for the best seeds).
    /// An answer that does not fit the job that is out is dropped (HelperAction::None, nothing changes).
    pub fn set_result(&mut self, r: HelperResult) -> HelperAction {
        let a = self.store_result(r);
        self.clamp_focus();
        a
    }

    /// B67: rows come and go with `busy` and answers ("Search again" is hidden while busy): keep focus on a real row.
    fn clamp_focus(&mut self) {
        self.focus = self.focus.min(self.row_count().saturating_sub(1));
    }

    fn store_result(&mut self, r: HelperResult) -> HelperAction {
        let fits = matches!(
            (&self.pending, &r),
            (Some(HelperJob::PriceAnySeed { .. }), HelperResult::Price(_))
                | (Some(HelperJob::FindSeeds { .. }), HelperResult::Seeds(_))
                | (Some(HelperJob::PriceSeeds { .. }), HelperResult::SeedPrices(_))
                | (Some(HelperJob::ExplainSocket { .. }), HelperResult::Explain(_))
        );
        if !fits {
            return HelperAction::None;
        }
        let job = self.pending.take();
        self.busy = false;
        match r {
            HelperResult::Price(p) => {
                self.status = price_status(p.note.as_deref(), p.total);
                self.price = Some(p);
                if self.screen() == Screen::Result && self.price_failed() {
                    self.focus = 1; // on "Search again"
                }
            }
            HelperResult::Seeds(hits) => {
                // seeds for another socket / other effects than the ones shown now: never show them here
                if job != self.find_job() {
                    self.status = "The socket or effects changed: press Find best seeds again.".into();
                    return HelperAction::Redraw;
                }
                self.seed_prices = None;
                if hits.is_empty() {
                    self.hits.clear();
                    self.status = "No seeds give these effects here. Try another socket.".into();
                    return HelperAction::Redraw;
                }
                self.hits = hits;
                // user went back while searching: keep the hits, do not jump screens
                if self.screen() != Screen::EffectPick {
                    self.status = "Seeds found.".into();
                    return HelperAction::Redraw;
                }
                self.push(Screen::SeedList);
                let Some(jewel) = self.picked_jewel() else { return HelperAction::Redraw };
                let seeds = self.hits.iter().map(|h| h.seed).collect();
                return self.start(HelperJob::PriceSeeds { jewel, conqueror: None, seeds }, "Checking trade prices...");
            }
            HelperResult::SeedPrices(p) => {
                self.status = price_status(p.note.as_deref(), p.total);
                if self.status.is_empty() && self.screen() == Screen::SeedList && p.searched < self.hits.len() {
                    self.status = format!("Prices for the best {} seeds.", p.searched);
                }
                self.seed_prices = Some(p);
            }
            HelperResult::Explain(e) => {
                if let Some(HelperJob::ExplainSocket { socket, .. }) = job {
                    self.socket = self.sockets.iter().position(|&s| s == socket);
                }
                self.explain = Some(e);
                self.status.clear();
                // back to the Explain screen with the lines for that socket
                if self.screen() == Screen::SocketPick && self.explaining() {
                    self.stack.pop();
                    self.focus = 1;
                }
            }
        }
        HelperAction::Redraw
    }

    /// FindSeeds for the picked jewel, socket and the effects that are on now (None = something missing).
    fn find_job(&self) -> Option<HelperJob> {
        let wants: Vec<(String, f64)> = self
            .effects
            .iter()
            .filter_map(|(w, on)| match &w.want {
                Want::Effect(id) if *on => Some((id.clone(), 1.0)),
                _ => None,
            })
            .collect();
        let socket = *self.socket.and_then(|i| self.sockets.get(i))?;
        Some(HelperJob::FindSeeds { jewel: self.picked_jewel()?, socket, wants })
    }

    /// WantList trigger hold: first row of the next jewel group (last row when none), or the start of this group
    /// (of the previous one when already there).
    fn jump_group(&mut self, down: bool) -> HelperAction {
        let key = |i: usize| self.wants.get(i).map(|w| (w.jewel, matches!(w.want, Want::Keystone(_))));
        let starts = |i: usize| i == 0 || key(i) != key(i - 1);
        let n = self.wants.len();
        let to = if down {
            (self.focus + 1..n).find(|&i| starts(i)).unwrap_or(n.saturating_sub(1))
        } else {
            (0..self.focus).rev().find(|&i| starts(i)).unwrap_or(0)
        };
        self.move_focus(to as i32 - self.focus as i32)
    }

    fn move_focus(&mut self, by: i32) -> HelperAction {
        let last = self.row_count().saturating_sub(1) as i64;
        let to = (self.focus as i64 + by as i64).clamp(0, last) as usize;
        if to == self.focus {
            return HelperAction::None;
        }
        self.focus = to;
        HelperAction::Redraw
    }

    fn push(&mut self, s: Screen) {
        self.stack.push(s);
        self.focus = 0;
    }

    /// Hold B / right click: back one screen, close on the first.
    fn back(&mut self) -> HelperAction {
        if self.stack.len() <= 1 {
            return HelperAction::Close;
        }
        let left = self.stack.pop();
        // land on the row that led to the screen just left
        self.focus = match self.screen() {
            Screen::QuickPicks if left == Some(Screen::WantList) => QUICK_PICKS.len(),
            Screen::QuickPicks => self.quick_index().unwrap_or(QUICK_PICKS.len()),
            Screen::WantList => self.picked.unwrap_or(0),
            Screen::SocketPick => self.socket.unwrap_or(0),
            Screen::EffectPick => self.effects.len(),
            Screen::Explain => 1, // "What it does near a socket"
            _ => 0,
        }
        .min(self.row_count().saturating_sub(1));
        if !self.busy {
            self.status.clear();
        }
        HelperAction::Redraw
    }

    /// QUICK_PICKS row of the picked want (None = picked from the full list, or not a quick pick).
    fn quick_index(&self) -> Option<usize> {
        let w = self.picked.and_then(|i| self.wants.get(i))?;
        QUICK_PICKS.iter().position(|(_, c)| w.want == Want::Keystone(*c))
    }

    fn picked_jewel(&self) -> Option<Jewel> {
        self.picked.and_then(|i| self.wants.get(i)).map(|w| w.jewel)
    }

    /// Hand a job to the worker unless one is already out.
    fn start(&mut self, job: HelperJob, status: &str) -> HelperAction {
        if self.busy {
            self.status = "Still searching, please wait.".into();
            return HelperAction::Redraw;
        }
        self.busy = true;
        self.status = status.into();
        self.pending = Some(job.clone());
        self.clamp_focus();
        HelperAction::Search(job)
    }

    /// Socket / effect changes wait for the job that is out (its answer is for the old choice).
    fn wait_if_busy(&mut self) -> Option<HelperAction> {
        self.busy.then(|| {
            self.status = "Still searching, please wait.".into();
            HelperAction::Redraw
        })
    }

    fn price_keystone(&mut self) -> HelperAction {
        let Some(item) = self.picked.and_then(|i| self.wants.get(i)).cloned() else { return HelperAction::None };
        let Want::Keystone(conqueror) = item.want else { return HelperAction::None };
        self.price = None;
        self.start(HelperJob::PriceAnySeed { jewel: item.jewel, conqueror }, "Searching trade...")
    }

    fn open_trade(&mut self, url: Option<String>) -> HelperAction {
        match url {
            Some(u) => HelperAction::OpenTrade(u),
            None => {
                self.status = if self.busy { "Still searching, please wait." } else { "No trade link yet." }.into();
                HelperAction::Redraw
            }
        }
    }

    fn press(&mut self) -> HelperAction {
        let row = self.focus;
        match self.screen() {
            Screen::Menu => {
                if row >= MENU.len() {
                    return HelperAction::None;
                }
                self.push(Screen::QuickPicks);
                HelperAction::Redraw
            }
            Screen::QuickPicks => {
                let Some(q) = quick_pick(row) else {
                    // "More..."
                    self.push(Screen::WantList);
                    if self.wants.is_empty() && self.status.is_empty() {
                        self.status = "Timeless data missing.".into();
                    }
                    return HelperAction::Redraw;
                };
                if let Some(a) = self.wait_if_busy() {
                    return a;
                }
                // the full list's row for this keystone (its longer words show on Result); not loaded: the quick row
                let found = self.wants.iter().position(|w| w.want == q.want);
                self.data_missing = found.is_none();
                let i = match found {
                    Some(i) => i,
                    None => {
                        self.wants.push(q);
                        self.wants.len() - 1
                    }
                };
                self.picked = Some(i);
                self.status.clear();
                self.push(Screen::Result);
                self.price_keystone()
            }
            Screen::WantList => {
                let Some(item) = self.wants.get(row).cloned() else { return HelperAction::None };
                if self.busy {
                    self.status = "Still searching, please wait.".into();
                    return HelperAction::Redraw;
                }
                self.picked = Some(row);
                self.status.clear();
                match item.want {
                    Want::Keystone(_) => {
                        self.push(Screen::Result);
                        self.price_keystone()
                    }
                    Want::Effect(_) => {
                        self.effects = self
                            .wants
                            .iter()
                            .enumerate()
                            .filter(|(_, w)| w.jewel == item.jewel && matches!(w.want, Want::Effect(_)))
                            .map(|(i, w)| (w.clone(), i == row))
                            .collect();
                        self.socket = None;
                        self.push(Screen::SocketPick);
                        if self.sockets.is_empty() {
                            self.status = "Tree data missing.".into();
                        }
                        HelperAction::Redraw
                    }
                }
            }
            Screen::Result if row == 1 => self.price_keystone(),
            Screen::Result => self.open_trade(self.price.as_ref().and_then(|p| p.url.clone())),
            Screen::SocketPick => {
                let Some(&id) = self.sockets.get(row) else { return HelperAction::None };
                if let Some(a) = self.wait_if_busy() {
                    return a;
                }
                if self.explaining() {
                    let Some(info) = self.explain.as_ref().and_then(|e| e.info) else { return HelperAction::None };
                    // `socket` is set by the answer, so the Explain lines and the socket shown always agree
                    return self.start(HelperJob::ExplainSocket { info, socket: id }, "Reading what it does there...");
                }
                self.socket = Some(row);
                self.push(Screen::EffectPick);
                HelperAction::Redraw
            }
            Screen::EffectPick => {
                if let Some(a) = self.wait_if_busy() {
                    return a;
                }
                if let Some(e) = self.effects.get_mut(row) {
                    e.1 = !e.1;
                    return HelperAction::Redraw;
                }
                match self.find_job() {
                    Some(HelperJob::FindSeeds { wants, .. }) if wants.is_empty() => {
                        self.status = "Turn on at least one effect.".into();
                        HelperAction::Redraw
                    }
                    Some(job) => self.start(job, "Finding best seeds..."),
                    None => HelperAction::None,
                }
            }
            Screen::SeedList => {
                if row < self.hits.len() {
                    return HelperAction::None;
                }
                self.open_trade(self.seed_prices.as_ref().and_then(|p| p.url.clone()))
            }
            Screen::Explain => {
                if row == 2 {
                    return self.open_trade(self.seed_prices.as_ref().and_then(|p| p.url.clone()));
                }
                let Some(info) = self.explain.as_ref().and_then(|e| e.info) else {
                    self.status = "Could not read this jewel.".into();
                    return HelperAction::Redraw;
                };
                if row == 1 {
                    if self.sockets.is_empty() {
                        self.status = "Tree data missing.".into();
                        return HelperAction::Redraw;
                    }
                    let at = self.socket.unwrap_or(0).min(self.sockets.len() - 1);
                    self.push(Screen::SocketPick);
                    self.focus = at;
                    return HelperAction::Redraw;
                }
                self.start(HelperJob::PriceSeeds { jewel: info.jewel, conqueror: info.conqueror, seeds: vec![info.seed] }, "Checking trade...")
            }
        }
    }
}

/// Status line for a trade answer: its note, "none for sale" on 0 matches, else empty.
fn price_status(note: Option<&str>, total: u64) -> String {
    match note {
        Some(n) => n.to_string(),
        None if total == 0 => "None for sale right now.".into(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Menu -> QuickPicks -> "More..." -> the full WantList.
    fn more(m: &mut HelperModel) {
        assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw);
        assert_eq!(m.screen(), Screen::QuickPicks);
        m.focus = QUICK_PICKS.len();
        assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw);
        assert_eq!((m.screen(), m.focus), (Screen::WantList, 0));
    }

    fn item(want: Want) -> WantItem {
        WantItem { label: "x".into(), detail: String::new(), jewel: Jewel::ElegantHubris, want }
    }

    #[test]
    fn back_lands_on_the_row_that_led_there() {
        let wants = vec![item(Want::Keystone(Conqueror::Caspiro)), item(Want::Effect("a".into())), item(Want::Effect("b".into()))];
        let mut m = HelperModel::new(wants, vec![1, 2], "L");
        more(&mut m);
        m.apply(NavEvent::Down);
        m.apply(NavEvent::Down);
        m.apply(NavEvent::Press); // want "b" -> SocketPick
        m.apply(NavEvent::Down);
        m.apply(NavEvent::Press); // socket 1 -> EffectPick
        assert_eq!(m.effects.iter().map(|e| e.1).collect::<Vec<_>>(), [false, true]);
        m.apply(NavEvent::Close);
        assert_eq!((m.screen(), m.focus), (Screen::SocketPick, 1));
        m.apply(NavEvent::Close);
        assert_eq!((m.screen(), m.focus), (Screen::WantList, 2));
    }

    #[test]
    fn find_seeds_needs_an_effect_on_and_empty_lists_are_safe() {
        let mut m = HelperModel::new(vec![item(Want::Effect("a".into()))], vec![7], "L");
        more(&mut m);
        m.apply(NavEvent::Press);
        m.apply(NavEvent::Press);
        m.apply(NavEvent::Press); // toggle "a" off
        m.apply(NavEvent::Down);
        assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw);
        assert!(!m.busy && !m.status.is_empty());
        // no wants / no sockets: nothing panics, no searches
        let mut e = HelperModel::new(vec![], vec![], "L");
        more(&mut e);
        assert!(e.status.contains("missing"));
        for ev in [NavEvent::Down, NavEvent::RaiseMin, NavEvent::Press, NavEvent::LowerMin, NavEvent::Up] {
            assert!(!matches!(e.apply(ev), HelperAction::Search(_)));
        }
        assert_eq!(e.focus, 0);
    }

    #[test]
    fn seeds_after_going_back_do_not_jump_screens() {
        let mut m = HelperModel::new(vec![item(Want::Effect("a".into()))], vec![7], "L");
        more(&mut m);
        m.apply(NavEvent::Press);
        m.apply(NavEvent::Press);
        m.apply(NavEvent::Down);
        assert!(matches!(m.apply(NavEvent::Press), HelperAction::Search(_)));
        m.apply(NavEvent::Close);
        let a = m.set_result(HelperResult::Seeds(vec![SeedHit { seed: 2000, score: 1.0, matches: vec![] }]));
        assert_eq!((a, m.screen(), m.busy), (HelperAction::Redraw, Screen::SocketPick, false));
    }

    fn explain_model() -> (HelperModel, crate::jewel::JewelInfo) {
        let info = crate::jewel::JewelInfo { jewel: Jewel::ElegantHubris, seed: 134460, conqueror: Some(Conqueror::Caspiro) };
        let e = Explain { title: "t".into(), lines: vec!["no socket".into()], info: Some(info) };
        let mut m = HelperModel::for_explain(e, "L");
        m.sockets = vec![10, 20, 30];
        (m, info)
    }

    /// B59: Explain -> "What it does near a socket" -> tree -> ExplainSocket -> the lines for that socket.
    #[test]
    fn b59_explain_near_a_socket() {
        let (mut m, info) = explain_model();
        assert_eq!(m.row_count(), 2, "Price on trade + What it does near a socket");
        m.apply(NavEvent::Down);
        assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw);
        assert_eq!((m.screen(), m.focus, m.row_count()), (Screen::SocketPick, 0, 3));
        m.apply(NavEvent::Down);
        assert_eq!(m.apply(NavEvent::Press), HelperAction::Search(HelperJob::ExplainSocket { info, socket: 20 }));
        assert!(m.busy && m.screen() == Screen::SocketPick);
        assert!(matches!(m.apply(NavEvent::Up), HelperAction::Redraw));
        assert!(!matches!(m.apply(NavEvent::Press), HelperAction::Search(_)), "one job at a time");
        // a wrong-kind answer is dropped
        assert_eq!(m.set_result(HelperResult::Seeds(vec![])), HelperAction::None);
        assert!(m.busy);
        let e2 = Explain { title: "t".into(), lines: vec!["near socket 20".into()], info: Some(info) };
        assert_eq!(m.set_result(HelperResult::Explain(e2.clone())), HelperAction::Redraw);
        assert_eq!((m.screen(), m.focus, m.socket, m.busy), (Screen::Explain, 1, Some(1), false));
        assert_eq!(m.explain.as_ref(), Some(&e2));
        // again: the tree starts on the socket shown; back lands on the row; back again closes
        m.apply(NavEvent::Press);
        assert_eq!((m.screen(), m.focus), (Screen::SocketPick, 1));
        assert_eq!(m.apply(NavEvent::Close), HelperAction::Redraw);
        assert_eq!((m.screen(), m.focus), (Screen::Explain, 1));
        assert_eq!(m.apply(NavEvent::Close), HelperAction::Close);
        // no sockets: says so, no tree
        let (mut m, _) = explain_model();
        m.sockets.clear();
        m.apply(NavEvent::Down);
        m.apply(NavEvent::Press);
        assert_eq!(m.screen(), Screen::Explain);
        assert!(m.status.contains("Tree data missing"));
    }

    /// B61: socket / effect changes wait while a seed search is out; seeds for another socket are never shown.
    #[test]
    fn b61_seeds_stay_tied_to_their_socket_and_effects() {
        let wants = vec![item(Want::Effect("a".into())), item(Want::Effect("b".into()))];
        let mut m = HelperModel::new(wants, vec![7, 8], "L");
        more(&mut m);
        m.apply(NavEvent::Press); // want "a" -> SocketPick
        m.apply(NavEvent::Press); // socket 7 -> EffectPick
        m.apply(NavEvent::Down);
        m.apply(NavEvent::Down);
        assert!(matches!(m.apply(NavEvent::Press), HelperAction::Search(HelperJob::FindSeeds { socket: 7, .. })));
        m.focus = 1;
        assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw);
        assert!(!m.effects[1].1, "effect toggles wait while searching");
        m.apply(NavEvent::Close); // back to SocketPick
        m.apply(NavEvent::Down);
        m.apply(NavEvent::Press);
        assert_eq!((m.screen(), m.socket), (Screen::SocketPick, Some(0)), "socket change waits while searching");
        // state changed some other way while the search was out: the answer is dropped, not shown under it
        m.socket = Some(1);
        let a = m.set_result(HelperResult::Seeds(vec![SeedHit { seed: 2000, score: 1.0, matches: vec![] }]));
        assert_eq!(a, HelperAction::Redraw);
        assert!(m.hits.is_empty() && !m.busy && m.status.contains("changed"), "{m:?}");
        // and with nothing out, a stray answer does nothing
        assert_eq!(m.set_result(HelperResult::Seeds(vec![SeedHit { seed: 2020, score: 1.0, matches: vec![] }])), HelperAction::None);
        assert!(m.hits.is_empty());
    }

    /// M-d: a failed keystone price gets a "Search again" row.
    #[test]
    fn md_result_search_again_after_a_failed_price() {
        let mut m = HelperModel::new(vec![item(Want::Keystone(Conqueror::Caspiro))], vec![], "L");
        more(&mut m);
        assert!(matches!(m.apply(NavEvent::Press), HelperAction::Search(HelperJob::PriceAnySeed { .. })));
        assert_eq!(m.row_count(), 1, "busy: no retry row");
        m.set_result(HelperResult::Price(JewelPrice { note: Some("trade busy, try again in 9 s".into()), ..Default::default() }));
        assert_eq!((m.row_count(), m.focus), (2, 1), "Search again, focused");
        let a = m.apply(NavEvent::Press);
        assert_eq!(a, HelperAction::Search(HelperJob::PriceAnySeed { jewel: Jewel::ElegantHubris, conqueror: Conqueror::Caspiro }));
        assert_eq!((m.row_count(), m.focus), (1, 0), "busy: retry row gone, focus on a real row (r2 minor)");
        m.set_result(HelperResult::Price(JewelPrice { total: 3, url: Some("u".into()), ..Default::default() }));
        assert_eq!((m.row_count(), m.focus), (1, 0), "priced: no retry row, focus back on the trade row (B67)");
        assert_eq!(m.apply(NavEvent::Press), HelperAction::OpenTrade("u".into()));
    }

    /// B67: a seed price answer without a link drops the Explain "Open trade search" row; focus follows.
    #[test]
    fn b67_focus_stays_on_a_row_when_seed_prices_shrink_the_list() {
        let (mut m, _) = explain_model();
        assert!(matches!(m.mouse(MouseEvent::Click(0)), HelperAction::Search(HelperJob::PriceSeeds { .. })));
        m.set_result(HelperResult::SeedPrices(SeedPrices { total: 1, url: Some("u".into()), ..Default::default() }));
        assert_eq!(m.row_count(), 3);
        assert!(matches!(m.mouse(MouseEvent::Click(0)), HelperAction::Search(_)));
        m.mouse(MouseEvent::Hover(2));
        assert_eq!(m.focus, 2);
        m.set_result(HelperResult::SeedPrices(SeedPrices { note: Some("trade busy".into()), ..Default::default() }));
        assert_eq!((m.row_count(), m.focus), (2, 1));
    }

    /// M-m: on WantList the trigger hold jumps between jewel groups.
    #[test]
    fn mm_want_list_jumps_jewel_groups() {
        let w = |j: Jewel, want: Want| WantItem { label: "x".into(), detail: String::new(), jewel: j, want };
        let mut wants = vec![w(Jewel::ElegantHubris, Want::Keystone(Conqueror::Caspiro)), w(Jewel::ElegantHubris, Want::Keystone(Conqueror::Cadiro))];
        wants.extend((0..3).map(|i| w(Jewel::LethalPride, Want::Keystone(Conqueror::ALL[4 + i]))));
        wants.extend((0..20).map(|i| w(Jewel::ElegantHubris, Want::Effect(format!("e{i}")))));
        wants.extend((0..2).map(|i| w(Jewel::HeroicTragedy, Want::Effect(format!("h{i}")))));
        let mut m = HelperModel::new(wants, vec![], "L");
        more(&mut m);
        let mut seen = vec![];
        for _ in 0..5 {
            m.apply(NavEvent::RaiseMin);
            seen.push(m.focus);
        }
        assert_eq!(seen, [2, 5, 25, 26, 26], "group starts, then the last row");
        m.focus = 10;
        m.apply(NavEvent::LowerMin);
        assert_eq!(m.focus, 5, "start of this group");
        m.apply(NavEvent::LowerMin);
        assert_eq!(m.focus, 2, "then the previous group");
        m.apply(NavEvent::LowerMin);
        m.apply(NavEvent::LowerMin);
        assert_eq!(m.focus, 0);
    }

    /// v4.1: Menu -> QuickPicks; a quick pick goes straight to the keystone Result + one price search; back lands
    /// on that pick; "More..." opens the full list and back from it lands on "More...".
    #[test]
    fn v41_quick_picks_go_straight_to_the_price() {
        let wants = vec![item(Want::Effect("a".into())), WantItem { label: "Long plain words".into(), detail: "d".into(), jewel: Jewel::MilitantFaith, want: Want::Keystone(Conqueror::Dominus) }];
        let mut m = HelperModel::new(wants, vec![7], "L");
        assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw);
        assert_eq!((m.screen(), m.focus, m.row_count()), (Screen::QuickPicks, 0, QUICK_PICKS.len() + 1));
        m.apply(NavEvent::Down);
        m.apply(NavEvent::Down);
        assert_eq!(m.apply(NavEvent::Press), HelperAction::Search(HelperJob::PriceAnySeed { jewel: Jewel::MilitantFaith, conqueror: Conqueror::Dominus }));
        assert_eq!((m.screen(), m.picked, m.busy), (Screen::Result, Some(1), true), "the full list's row is used");
        assert!(!m.data_missing);
        assert_eq!(m.wants.len(), 2, "nothing added when the list has it");
        assert_eq!(m.apply(NavEvent::Close), HelperAction::Redraw);
        assert_eq!((m.screen(), m.focus), (Screen::QuickPicks, 2), "back on the pick");
        assert!(!matches!(m.apply(NavEvent::Press), HelperAction::Search(_)), "busy: one job at a time");
        m.set_result(HelperResult::Price(JewelPrice { total: 1, url: Some("u".into()), ..Default::default() }));
        // a pick the list does not have (data missing): the quick row itself
        m.focus = 0;
        assert_eq!(m.apply(NavEvent::Press), HelperAction::Search(HelperJob::PriceAnySeed { jewel: Jewel::ElegantHubris, conqueror: Conqueror::Caspiro }));
        assert_eq!(m.wants.last().map(|w| w.label.as_str()), Some("Ignore attribute requirements"));
        assert!(m.data_missing, "the Result keeps the data-missing hint (status is used by the price)");
        m.set_result(HelperResult::Price(JewelPrice::default()));
        m.apply(NavEvent::Close);
        assert_eq!((m.screen(), m.focus), (Screen::QuickPicks, 0));
        // More... -> full list -> back lands on More... -> back to Menu -> close
        m.focus = QUICK_PICKS.len();
        m.apply(NavEvent::Press);
        assert_eq!(m.screen(), Screen::WantList);
        m.apply(NavEvent::Close);
        assert_eq!((m.screen(), m.focus), (Screen::QuickPicks, QUICK_PICKS.len()));
        m.apply(NavEvent::Close);
        assert_eq!((m.screen(), m.focus), (Screen::Menu, 0));
        assert_eq!(m.apply(NavEvent::Close), HelperAction::Close);
        // a keystone picked from the full list: back goes to the full list, not the quick picks
        let mut m = HelperModel::new(vec![item(Want::Keystone(Conqueror::Caspiro))], vec![], "L");
        more(&mut m);
        m.apply(NavEvent::Press);
        m.apply(NavEvent::Close);
        assert_eq!(m.screen(), Screen::WantList);
    }

    #[test]
    fn v41_quick_pick_rows() {
        let q = quick_pick(0).unwrap();
        assert_eq!((q.label.as_str(), q.detail.as_str()), ("Ignore attribute requirements", "Elegant Hubris, Caspiro - any seed works"));
        assert_eq!(quick_pick(4).map(|q| q.jewel), Some(Jewel::LethalPride));
        assert!(quick_pick(5).is_none());
        // the keystones the plan names
        let names: Vec<&str> = QUICK_PICKS.iter().map(|(_, c)| c.name()).collect();
        assert_eq!(names, ["Caspiro", "Maxarius", "Dominus", "Avarius", "Kaom"]);
    }
}
