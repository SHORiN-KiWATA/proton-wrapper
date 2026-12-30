//! What every window here has in common: its look, menus, dialogs and lists, and what the keys and the pointer do in them.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use qingqi::bar::{Bar, Control};
use qingqi::theme::{self, Rgba, Theme};
use qingqi::watch::Watcher;
use qingqi::edit::{Did, TextEdit};
use qingqi::el::{Color, Cut, Grip, col, el, field, picture, row, text};
use qingqi::fade::Fade;
use qingqi::font::Fonts;
use qingqi::keys::Key;
use qingqi::paint::{Painter, Pixels};
use qingqi::scroll::Scroll;
use qingqi::widgets::{self, circle, rounded, symbol};
use qingqi::window::{AROUND, Button, Cursor, Event, Popup, Program, Side, Waker, Window};

use crate::text::t;

pub type El = qingqi::el::El<Act>;

/// A line of text that can be typed in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field { Search, Name, Path, Exe, Prefix, Args, Env, Size, Rate, More }

/// Folders that can be opened.
#[derive(Clone, PartialEq, Debug)]
pub enum Place { Prefix, Settings, Icons, Entries, Logs }

/// What's done with something in a list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Do { Run, Close, Set, More, Log, Folder, Rename, Export, Forget, Programs, Delete, Kill, Add }

/// The parts of the form that aren't text.
#[derive(Clone, PartialEq, Debug)]
pub enum Part { Exe, Prefix, Runners, Runner(usize), Sizes, Size(String), Rates, Rate(String), Hud, Wayland, Gamescope, Full, Fsr }

/// What a press does.
#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    /** One of the window's own buttons. */ Window(Control),
    Nothing, Field(Field), /** A list, by its key. */ List, /** The strip of the scroll bar of this. */ Bar(String), /** An item of the menu. */ Item(usize), Say(&'static str),
    Cancel, Ok,
    Page(usize), Prefixes, Prefix(PathBuf), Other, More, Net, Update, New, /** Those in this prefix. */ KillAll(PathBuf), DeletePrefix(PathBuf), Open(Place),
    /** Something in a list, by what it's known by. */ Row(String), On(String, Do),
    Copy, Form(Part), Change, Start,
}

/// Small signs, drawn here.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sign { Search, Plus, Lines, Cross, Folder, Dots, Down, Tick }
fn draw(s: Sign, id: u32, px: u32) -> Pixels {
    const W: f32 = 2.1;
    let make = |v: &[(Vec<[f32; 2]>, f32)]| symbol(id, px, 24.0, &v.iter().map(|l| (&l.0[..], l.1)).collect::<Vec<_>>());
    let line = |v: &[[f32; 2]]| (v.to_vec(), W);
    match s {
        Sign::Search => make(&[(circle(11.0, 11.0, 6.0), W), line(&[[15.5, 15.5], [20.0, 20.0]])]),
        Sign::Plus => make(&[line(&[[12.0, 5.0], [12.0, 19.0]]), line(&[[5.0, 12.0], [19.0, 12.0]])]),
        Sign::Lines => make(&[7.0, 12.0, 17.0].map(|y| line(&[[5.0, y], [19.0, y]]))),
        Sign::Cross => make(&[line(&[[7.0, 7.0], [17.0, 17.0]]), line(&[[17.0, 7.0], [7.0, 17.0]])]),
        Sign::Folder => make(&[(rounded(&[[4.0, 5.5], [9.5, 5.5], [11.5, 8.0], [20.0, 8.0], [20.0, 19.0], [4.0, 19.0]], 2.4, true), W)]),
        Sign::Dots => make(&[5.0, 12.0, 19.0].map(|y| (vec![[12.0, y]], 3.8))),
        Sign::Down => make(&[line(&[[7.0, 10.0], [12.0, 15.0], [17.0, 10.0]])]),
        Sign::Tick => make(&[(vec![[6.5, 12.5], [10.5, 16.5], [17.5, 8.5]], 2.8)]),
    }
}

/// How a button looks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind { Plain, /** The usual thing to do. */ Soft, /** Ends something. */ Red, /** What Enter does. */ Main, /** Ends everything. */ Alarm }

/// The user's colours, ready to draw with.
#[derive(Clone, Copy)]
pub struct Look { pub back: Color, pub card: Color, pub text: Color, pub dim: Color, pub accent: Color, pub accent_text: Color, pub menu: Color, pub border: Color, pub button: Color, pub hover: Color, pub soft: Color, pub red: Color, pub soft_red: Color, pub off: Color, pub size: f32, pub small: f32 }
fn c(v: Rgba) -> Color { v.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8) }
pub fn a(c: Color, k: f32) -> Color { [c[0], c[1], c[2], (c[3] as f32 * k).round() as u8] }
fn mix(a: Color, b: Color, k: f32) -> Color { std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * k).round() as u8) }
impl Look {
    fn new(t: &Theme) -> Self {
        let (text, card, accent) = (c(t.text), c(t.view), c(t.accent));
        let sum = |c: Color| c[0] as u32 + c[1] as u32 + c[2] as u32;
        let dark = sum(text) > sum(card);
        let red = if dark { [0xff, 0x8f, 0x8a, 255] } else { [0xc9, 0x34, 0x34, 255] };
        let soft = |c, d, l| a(c, if dark { d } else { l });
        Look { back: c(t.chrome), card, text, dim: a(text, 0.6), accent, accent_text: c(t.accent_text), menu: c(t.menu), border: soft(c(t.border), 0.6, 1.0), button: if dark { a(text, 0.13) } else { a(mix(text, accent, 0.5), 0.12) }, hover: a(text, 0.07), soft: soft(accent, 0.42, 0.22), red, soft_red: soft(red, 0.24, 0.14), off: a(text, 0.3), size: t.font_size, small: t.font_size * 0.9 }
    }
    pub fn t(&self, s: impl Into<String>) -> El { text(s, self.size, self.text) }
    pub fn s(&self, s: impl Into<String>) -> El { text(s, self.small, self.dim) }
    pub fn card(&self) -> El { col().w_full().radius(15.0).fill(self.card).border(self.border) }
    /// The edge of a card once more, over what scrolls in it.
    pub fn edge(&self) -> El { el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).radius(15.0).border(self.border) }
}

pub enum Item { Line, Do { label: String, more: String, act: Act, on: bool, red: bool, tick: bool } }
pub fn item(label: &str, act: Act) -> Item { Item::Do { label: label.into(), more: String::new(), act, on: true, red: false, tick: false } }
impl Item {
    pub fn red(mut self) -> Self { if let Item::Do { red, .. } = &mut self { *red = true; } self }
    pub fn only_if(mut self, v: bool) -> Self { if let Item::Do { on, .. } = &mut self { *on = v; } self }
    pub fn ticked(mut self, v: bool) -> Self { if let Item::Do { tick, .. } = &mut self { *tick = v; } self }
    pub fn more(mut self, v: String) -> Self { if let Item::Do { more, .. } = &mut self { *more = v; } self }
}
pub struct Menu { id: u64, at: [f32; 4], items: Vec<Item>, wide: f32 }
const ITEM: f32 = 37.0;
const LINE: f32 = 13.0;
const EDGE: f32 = 7.0;
fn height(v: &[Item]) -> f32 { v.iter().map(|i| if matches!(i, Item::Line) { LINE } else { ITEM }).sum::<f32>() + EDGE * 2.0 }

/// How high things in a list are.
pub const ROW: f32 = 66.0;
/// What the keys are on in a list.
pub struct Rows { pub key: &'static str, /** Whether what comes after something takes its place when it's gone. */ pub follows: bool, pub ids: Vec<String>, pub at: Option<String>, was: usize, /** Which of its buttons. */ pub on: usize, /** How many each has. */ pub buttons: usize }
impl Rows {
    pub fn new(key: &'static str, buttons: usize) -> Self { Rows { key, follows: true, ids: vec![], at: None, was: 0, on: 0, buttons } }
    pub fn index(&self) -> Option<usize> { let a = self.at.as_ref()?; self.ids.iter().position(|i| i == a) }
    /// For what a key ends: that never means another than what was chosen.
    pub fn exact(mut self) -> Self { self.follows = false; self }
    /// Others are listed now. What was chosen stays so, and if it's gone, it's what comes after it.
    pub fn set(&mut self, ids: Vec<String>) {
        self.ids = ids;
        if self.at.is_some() { match self.index() { Some(i) => self.was = i, None => self.at = self.ids.get(self.was.min(self.ids.len().saturating_sub(1))).filter(|_| self.follows).cloned() } }
    }
    pub fn go(&mut self, i: usize) { self.at = self.ids.get(i).cloned(); self.was = i; }
    fn step(&mut self, k: &Key, page: usize) -> bool {
        let (n, i) = (self.ids.len(), self.index());
        if n == 0 { return false; }
        let to = match k {
            Key::Down => i.map_or(0, |i| i + 1), Key::Up => i.map_or(n - 1, |i| i.saturating_sub(1)),
            Key::PageDown => i.unwrap_or(0) + page, Key::PageUp => i.unwrap_or(0).saturating_sub(page),
            Key::Home => 0, Key::End => n - 1,
            Key::Left if self.buttons > 0 => { self.on = self.on.saturating_sub(1); i.unwrap_or(0) }
            Key::Right if self.buttons > 0 => { self.on = (self.on + 1).min(self.buttons - 1); i.unwrap_or(0) }
            _ => return false,
        };
        self.go(to.min(n - 1));
        true
    }
}

#[derive(Default)]
enum Held { #[default] None, /** What was pressed, by its key, and what for. */ On(String, Act), Text(Field), /** A scroll bar, and how far below the top of its handle. */ Bar(String, f32) }

/// The state of a window that isn't about what's in it.
pub struct Ui {
    /** The window's own buttons, where we have to draw them. */ pub frame: Option<Bar>,
    pub l: Look, theme: Theme, waker: Waker, _watcher: Option<Watcher>, restyled: mpsc::Receiver<()>, signs: RefCell<HashMap<(Sign, u32), Rc<Pixels>>>, /** Pixels per point. */ pub k: f32,
    tree: El, menus: Vec<(u64, [f32; 4], El)>, pub menu: Option<Menu>, menu_no: u64, /** The keys have moved the light in a menu, and the pointer hasn't since it was there. */ keyed: Option<(f32, f32)>, pointer: (f32, f32), at: Option<(f32, f32)>, pub hot: String, held: Held, pressed: String,
    /// What the keys are on, and whether that shows.
    pub focus: String, pub ring: bool,
    pub scrolls: HashMap<String, Scroll>, lists: RefCell<HashMap<&'static str, f32>>,
    dialog: Fade<Act>, veil: Fade<Act>, note_fade: Fade<Act>, /** What's said, until when, and the number of it. */ note: Option<(String, Option<Instant>, u64)>, /** What's said for as long as it goes on. */ going_on: Option<String>, notes: u64, family: String, reads: Vec<(u64, Field)>, frames: u32, /** A key that has opened or closed something does no more until it's up again. */ spent: bool, pub fresh: Cell<bool>,
}

/// Tells when the desktop's settings may have changed, and once when they've been asked for.
pub fn restyles(waker: Waker) -> (Watcher, mpsc::Receiver<()>) {
    let (tell, restyled) = mpsc::channel();
    let ask = move || { theme::refresh_interface(); tell.send(()).ok(); waker.wake(); };
    let watcher = Watcher::new({ let ask = ask.clone(); move |_| { std::thread::sleep(Duration::from_millis(200)); ask() } });
    for p in ["gtk-3.0", "dconf"] { watcher.add(&qingqi::config_dir().join(p)); }
    std::thread::spawn(ask);
    (watcher, restyled)
}

impl Ui {
    /// `waker` is the window's.
    pub fn new(theme: Theme, waker: Waker) -> Self {
        let (watcher, restyled) = restyles(waker.clone());
        Ui {
            frame: None,
            l: Look::new(&theme), theme, waker, _watcher: Some(watcher), restyled, signs: RefCell::default(), k: 1.0, tree: el(), menus: vec![], menu: None, menu_no: 0, keyed: None, pointer: (-1.0, -1.0), at: None, hot: String::new(), held: Held::None, pressed: String::new(), focus: String::new(), ring: false,
            scrolls: HashMap::new(), lists: RefCell::default(), dialog: Fade::default(), veil: Fade::default(), note_fade: Fade::default(), note: None, going_on: None, notes: 0, family: String::new(), reads: vec![], frames: 0, spent: false, fresh: Cell::new(false),
        }
    }
    pub fn waker(&self) -> Waker { self.waker.clone() }
    /// Says something for a moment.
    pub fn say(&mut self, s: impl Into<String>) { self.notes += 1; self.note = Some((s.into(), Some(Instant::now() + Duration::from_secs(4)), self.notes)); }
    /// Says what's going on, until it's told that nothing is.
    pub fn going_on(&mut self, s: Option<&str>) { self.going_on = s.map(Into::into); if s.is_some() || self.note.as_ref().is_some_and(|n| n.1.is_none()) { self.say_on(); } }
    fn say_on(&mut self) { self.notes += 1; self.note = self.going_on.clone().map(|s| (s, None, self.notes)); }
    fn forget_note(&mut self, now: Instant) -> bool { let over = self.note.as_ref().is_some_and(|n| n.1.is_some_and(|t| t <= now)); if over { self.say_on(); } over }
    /// Whether nothing is open or being pressed that a change of what's in the window could pull away.
    pub fn is_free(&self) -> bool { self.menu.is_none() && matches!(self.held, Held::None) }

    // Parts

    pub fn sign(&self, s: Sign, size: f32, tint: Color) -> El {
        let px = (size * self.k).round().max(1.0) as u32;
        let mut m = self.signs.borrow_mut();
        let id = m.len() as u32 + 1;
        picture(Some(m.entry((s, px)).or_insert_with(|| Rc::new(draw(s, id, px))).clone()), size, tint)
    }
    fn colours(&self, k: Kind) -> (Color, Color) { let l = &self.l; match k { Kind::Plain => (l.button, l.text), Kind::Soft => (l.soft, l.text), Kind::Red => (l.soft_red, l.red), Kind::Main => (l.accent, l.accent_text), Kind::Alarm => ([0xd8, 0x44, 0x3f, 255], [255; 4]) } }
    pub fn button(&self, key: impl Into<String>, label: &str, k: Kind, act: Act) -> El {
        let (back, fore) = self.colours(k);
        row().key(key).label(label).h(36.0).px(15.0).center().radius(10.0).fill(back).hover(self.l.hover).press(a(self.l.text, 0.14)).on_press(act).child(text(label, self.l.size, fore))
    }
    /// One at the end of a dialog.
    pub fn choice(&self, key: &str, label: &str, k: Kind, act: Act) -> El { self.button(key, label, k, act).px(22.0) }
    pub fn small(&self, key: impl Into<String>, label: &str, s: Sign, k: Kind, act: Act) -> El {
        let (back, fore) = self.colours(k);
        row().key(key).label(label).size(36.0, 36.0).center().radius(10.0).fill(back).hover(self.l.hover).press(a(self.l.text, 0.14)).on_press(act).child(self.sign(s, 19.0, fore))
    }
    fn frame(&self, on: bool) -> El { let e = row().h(36.0).w_full().px(12.0).gap(9.0).center_y().radius(10.0).fill(self.l.card); if on { e.ring(self.l.accent, 1.5) } else { e.border(self.l.border) } }
    pub fn input(&self, e: &TextEdit, f: Field, hint: &str) -> El { self.frame(e.focused).on_press(Act::Field(f)).key(format!(".{f:?}")).child(self.line(e, f, hint)) }
    fn line(&self, e: &TextEdit, f: Field, hint: &str) -> El { field(e, hint, self.l.size, self.l.text, a(self.l.dim, 0.8), a(self.l.accent, 0.35)).key(format!("{f:?}")).label(hint).grow(1.0).on_press(Act::Field(f)) }
    pub fn search(&self, e: &TextEdit, hint: &str) -> El { let i = self.input(e, Field::Search, hint); let mut i = i; i.kids.insert(0, self.sign(Sign::Search, 19.0, self.l.text)); i }
    /// A choice of several, and the menu that opens is as wide.
    pub fn combo(&self, key: &str, label: &str, act: Act) -> El { self.frame(false).key(key).label(label).hover(self.l.hover).on_press(act).child(self.l.t(label).grow(1.0).cut(Cut::Middle)).child(self.sign(Sign::Down, 19.0, self.l.dim)) }
    /// A text field with usual values to choose from.
    pub fn entry(&self, e: &TextEdit, f: Field, hint: &str, key: &str, label: &str, act: Act) -> El { self.input(e, f, hint).pr(6.0).key(format!("at-{key}")).child(row().key(key).label(label).size(26.0, 26.0).center().radius(8.0).hover(self.l.hover).on_press(act).child(self.sign(Sign::Down, 19.0, self.l.dim))) }
    /// With a reason it can't be ticked, and says why.
    pub fn check(&self, key: &str, label: &str, on: bool, but: Option<&'static str>, act: Act) -> El {
        let (l, k) = (&self.l, if but.is_some() { 0.45 } else { 1.0 });
        let tick = (on && but.is_none()).then(|| self.sign(Sign::Tick, 19.0, l.accent_text).pic.map(|p| p.0)).flatten();
        row().key(key).label(label).h(24.0).pr(4.0).gap(8.0).center_y().radius(6.0).on_press(but.map_or(act, Act::Say)).child(widgets::check(tick, 19.0, l.accent, a(l.off, k), l.accent_text)).child(text(label, l.size, a(l.text, k)))
    }
    pub fn switch(&self, key: &str, label: &str, on: bool, but: Option<&'static str>, act: Act) -> El { widgets::switch(on, if on { self.l.accent } else { a(self.l.off, if but.is_some() { 0.45 } else { 1.0 }) }, [255; 4]).key(key).label(label).on_press(but.map_or(act, Act::Say)) }

    fn bar(&self, key: &str) -> Option<El> {
        let s = self.scrolls.get(key)?;
        let (y, h) = s.handle()?;
        let (strip, shown) = (format!(".bar-{key}"), s.bar.shown());
        let e = el().key(strip.clone()).pin(None, Some(0.0), Some(0.0), Some(0.0)).w(12.0).on_press(Act::Bar(key.into()));
        Some(if shown == 0.0 { e } else { e.child(el().key(strip).pin(None, Some(y + 3.0), Some(3.0), None).size(5.0, h - 6.0).radius(2.5).fill(a(self.l.text, 0.22 * shown)).hover(a(self.l.text, 0.3 * shown))) })
    }
    /// Something that may be higher than there's room for.
    pub fn scrolled(&self, key: &str, e: El) -> El { let at = self.scrolls.get(key).map_or(0.0, |s| s.at); col().w_full().child(e.key(key).w_full().grow(1.0).scroll(at)).children(self.bar(key)) }
    /// Many of one height, of which only those in sight are made.
    pub fn list(&self, key: &'static str, high: f32, n: usize, take: Option<Act>, make: impl Fn(usize) -> El) -> El {
        let (at, view) = self.scrolls.get(key).map_or((0.0, 0.0), |s| (s.at.min((n as f32 * high - s.view).max(0.0)), s.view));
        self.lists.borrow_mut().insert(key, n as f32 * high);
        let mut e = el().key(key).w_full().grow(1.0).scroll(0.0);
        e.action = take;
        let (first, last) = ((at / high) as usize, (((at + view) / high).ceil() as usize).min(n));
        col().w_full().child(e.children((first..last).map(|i| make(i).pin(Some(0.0), Some(i as f32 * high - at), Some(0.0), None)))).children(self.bar(key))
    }
    /// Something in a list: its picture, two lines, and what can be done with it.
    pub fn row(&self, rows: &Rows, i: usize, icon: El, [title, below]: [&str; 2], faint: bool, buttons: Vec<El>) -> El {
        let (l, id) = (&self.l, &rows.ids[i]);
        let k = if faint { 0.55 } else { 1.0 };
        let mut e = row().h(ROW).w_full().px(14.0).gap(9.0).center_y().on_press(Act::Row(id.clone())).key(format!(".row-{id}"));
        if rows.at.as_ref() == Some(id) { e = e.child(el().pin(Some(6.0), Some(3.0), Some(6.0), Some(4.0)).radius(11.0).fill(a(l.accent, 0.1))); }
        e.child(el().pin(Some(14.0), None, Some(14.0), Some(0.0)).h(1.0).fill(l.border)).child(icon)
            .child(col().grow(1.0).child(text(title, l.size, a(l.text, k)).bold().w_full().cut(Cut::End)).child(text(below, l.small, a(l.dim, k)).w_full().cut(Cut::Middle)))
            .children(buttons)
    }
    /// What a list says when there's nothing in it.
    pub fn nothing(&self, s: &str) -> El { col().w_full().grow(1.0).center().child(self.l.s(s)) }

    /// A dialog with its title, and its buttons at the right.
    pub fn sheet(&self, wide: f32, title: &str, body: Vec<El>, left: Vec<El>, buttons: Vec<El>) -> El {
        let l = &self.l;
        let title = (!title.is_empty()).then(|| text(title, l.size * 1.2, l.text).bold().w_full().cut(Cut::Wrap(3)));
        col().key("dialog").w(wide).padding(20.0).gap(14.0).radius(16.0).fill(l.back).border(l.border).shadow(30.0).on_press(Act::Nothing).children(title).children(body).child(row().w_full().gap(9.0).center_y().children(left).child(el().grow(1.0)).children(buttons))
    }

    // Menus

    pub fn open(&mut self, at: [f32; 4], wide: f32, items: Vec<Item>) { self.menu_no += 1; self.menu = Some(Menu { id: self.menu_no, at, items, wide }); self.scrolls.remove("menu"); self.fresh.set(true); }
    /// The menu of what has this key, right below it. Without a width it's as wide as that.
    pub fn open_by(&mut self, key: &str, wide: Option<f32>, items: Vec<Item>) {
        let Some(r) = self.tree.find(&|e| e.key == key || e.key == format!("at-{key}")).map(|e| e.rect) else { return };
        // A field's own is as wide as the field.
        let r = self.tree.find(&|e| e.key == format!("at-{key}")).map_or(r, |e| e.rect);
        let w = wide.unwrap_or(r[2]);
        // It ends where the button does.
        self.open([if wide.is_some() { r[0] + r[2] - 1.0 } else { r[0] }, r[1] - 4.0, 1.0, r[3] + 8.0], w, items);
        if let Some(m) = &mut self.menu && wide.is_some() { m.at[0] -= w - 1.0; }
        if self.ring && let Some(i) = self.menu.as_ref().and_then(|m| m.items.iter().position(|i| matches!(i, Item::Do { tick: true, .. })).or_else(|| next(&m.items, None, 1))) { self.light(i); }
    }
    fn light(&mut self, i: usize) {
        self.hot = format!("item-{i}");
        self.keyed = Some(self.pointer);
        let (Some(m), s) = (&self.menu, self.scrolls.entry("menu".into()).or_default()) else { return };
        s.show(height(&m.items[..i]) - EDGE, ITEM, EDGE);
    }
    fn menu_view(&self, m: &Menu, high: f32) -> El {
        let l = &self.l;
        let ticks = m.items.iter().any(|i| matches!(i, Item::Do { tick: true, .. }));
        let mut v = col().key("menu").px(EDGE).py(EDGE).radius(16.0).fill(l.menu).border(l.border).shadow(24.0).on_press(Act::Nothing);
        if height(&m.items) > high { v = v.scroll(self.scrolls.get("menu").map_or(0.0, |s| s.at)); }
        v.children(m.items.iter().enumerate().map(|(i, it)| match it {
            Item::Line => col().h(LINE).w_full().px(10.0).center_y().child(el().h(1.0).w_full().fill(l.border)),
            Item::Do { label, more, on, red, tick, .. } => {
                let c = if *red { l.red } else { l.text };
                let e = row().key(format!("item-{i}")).label(label.clone()).h(ITEM).w_full().px(14.0).gap(10.0).center_y().radius(10.0).child(text(label.clone(), l.size, if *on { c } else { a(c, 0.4) }).cut(Cut::Middle).grow(1.0)).children((!more.is_empty()).then(|| l.s(more.clone()).cut(Cut::Middle))).children(ticks.then(|| if *tick { self.sign(Sign::Tick, 17.0, l.accent) } else { el().size(17.0, 17.0) }));
                if *on { e.hover(a(l.text, 0.08)).press(a(l.accent, 0.3)).on_press(Act::Item(i)) } else { e.on_press(Act::Nothing) }
            }
        }))
    }
    fn menu_at(&self, x: f32, y: f32) -> Option<(&El, f32, f32)> { self.menus.iter().rev().find(|(_, r, _)| x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3]).map(|(_, r, e)| (e, x - r[0] + AROUND, y - r[1] + AROUND)) }
    fn under(&self, x: f32, y: f32, want: &impl Fn(&El) -> bool) -> Option<&El> { if self.menus.is_empty() { self.tree.hit(x, y, want) } else { let (e, x, y) = self.menu_at(x, y)?; e.hit(x, y, want) } }
    fn hit(&self, x: f32, y: f32) -> Option<&El> { self.under(x, y, &|e| e.action.is_some()) }

    /// What Tab goes through, in order: everything that can be pressed, but of a list only the whole.
    fn stops(&self) -> Vec<(String, Option<Act>)> {
        fn go(e: &El, out: &mut Vec<(String, Option<Act>)>) {
            if !e.key.is_empty() && !e.key.starts_with(['.', '@']) && !matches!(e.action, Some(Act::Window(_))) && !matches!(e.action, None | Some(Act::Nothing)) && !e.key.starts_with("at-") { out.push((e.key.clone(), e.action.clone())); }
            for k in &e.kids { go(k, out); }
        }
        let mut v = vec![];
        go(self.tree.find(&|e| e.key == "dialog").unwrap_or(&self.tree), &mut v);
        v
    }
}
/// What's below a dialog and around it. It takes presses so that nothing under it does.
pub fn is_ground(e: &El) -> bool { e.action == Some(Act::Nothing) }
/// The next item that can be chosen, from the end or the beginning if there's none before.
fn next(v: &[Item], at: Option<usize>, by: isize) -> Option<usize> {
    let n = v.len() as isize;
    let from = at.map_or(if by > 0 { -1 } else { n }, |i| i as isize);
    (1..=n).map(|s| (from + by * s).rem_euclid(n + (at.is_none()) as isize)).find(|i| *i < n && matches!(v[*i as usize], Item::Do { on: true, .. })).map(|i| i as usize)
}

/// What's in a window.
pub trait Screen {
    /// Whether it has a place for the window's own buttons.
    const BARS: bool = false;
    /// All but the dialog. `w` and `h` are the window's, in points.
    fn view(&mut self, ui: &Ui, p: &mut Painter, w: f32, h: f32) -> El;
    /// Which dialog is open over it, by a number of its own, and what it looks like.
    fn dialog(&self) -> Option<u64> { None }
    fn dialog_view(&mut self, _: &Ui, _: &mut Painter, _w: f32, _h: f32) -> El { el() }
    /// The texts that can be edited now.
    fn fields(&mut self) -> Vec<(Field, &mut TextEdit)>;
    /// Where what's typed goes when the keys are elsewhere.
    fn typing(&self) -> Option<Field> { None }
    fn typed(&mut self, _: Field, _: &mut Ui) {}
    fn rows(&mut self) -> Option<&mut Rows> { None }
    fn act(&mut self, a: Act, ui: &mut Ui, w: &mut Window);
    /// The second press of two.
    fn twice(&mut self, _: &Act, _: &mut Ui, _: &mut Window) {}
    /// The right button at a place.
    fn right(&mut self, _: &Act, _: (f32, f32), _: &mut Ui, _: &mut Window) {}
    /// Keys nothing else had a use for. False if it hasn't either.
    fn key(&mut self, k: &Key, ui: &mut Ui, w: &mut Window) -> bool;
    /// Something has come from another thread, or it's time to look. Whether anything has changed.
    fn poll(&mut self, ui: &mut Ui, w: &mut Window) -> bool;
    /// Waits a moment for what would otherwise pop up later. Whether something came.
    fn wait(&mut self, _: Duration) -> bool { false }
    /// A frame has been laid out: how high it wants to be.
    fn laid(&mut self, _: &El, _: &mut Window) {}
    fn close(&mut self, _: &mut Ui, w: &mut Window) { w.close(); }
}

pub struct Host<S> { pub ui: Ui, pub s: S }

impl<S: Screen> Host<S> {
    fn focused(&mut self) -> Option<Field> { self.s.fields().into_iter().find(|f| f.1.focused).map(|f| f.0) }
    fn focus(&mut self, f: Option<Field>) { for (g, e) in self.s.fields() { e.focused = Some(g) == f; } if let Some(f) = f { self.ui.focus = format!("{f:?}"); } }
    fn edit(&mut self, f: Field) -> Option<&mut TextEdit> { self.s.fields().into_iter().find(|e| e.0 == f).map(|e| e.1) }

    /// A key for the text it goes to. False if it does nothing there.
    fn edit_key(&mut self, k: &Key, w: &mut Window) -> bool {
        let own = self.focused();
        let Some(f) = own.or_else(|| self.s.typing()) else { return false };
        // The arrows are the list's then, and a space presses the button the keys are on.
        if own.is_none() && !matches!(k, Key::Text(_) | Key::Backspace | Key::Command('v' | 'z' | 'y')) { return false; }
        let m = w.key_mods();
        let Some(e) = self.edit(f) else { return false };
        if own.is_none() { let n = e.text.len(); e.set_selection(n, n); }
        match e.press(k, m) {
            Did::No => return false,
            Did::Moved => {}
            Did::Typed => self.s.typed(f, &mut self.ui),
            Did::Copy(t) => if !t.is_empty() { w.copy_text(&t); } else { return false },
            Did::Cut(t) => { if !t.is_empty() { w.copy_text(&t); } self.s.typed(f, &mut self.ui); }
            Did::Paste => { let have = w.formats(); if let Some(t) = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"].iter().find(|t| have.iter().any(|h| h == *t)) { let id = w.read(t); self.ui.reads.push((id, f)); } }
        }
        true
    }
    fn menu_key(&mut self, k: &Key, w: &mut Window) {
        let Some(m) = &self.ui.menu else { return };
        let at = self.ui.hot.strip_prefix("item-").and_then(|i| i.parse().ok());
        let to = match k {
            Key::Escape => { self.ui.menu = None; return; }
            Key::Down => next(&m.items, at, 1), Key::Up => next(&m.items, at, -1), Key::Home => next(&m.items, None, 1), Key::End => next(&m.items, None, -1),
            Key::Enter if !w.key_repeats() => return if let Some(i) = at { self.act(Act::Item(i), w); },
            Key::Text(t) if t == " " && !w.key_repeats() => return if let Some(i) = at { self.act(Act::Item(i), w); },
            _ => return,
        };
        if let Some(i) = to { self.ui.light(i); }
    }
    fn on_key(&mut self, k: Key, w: &mut Window) {
        if !w.key_repeats() { self.ui.spent = false; } else if self.ui.spent || k == Key::Escape { return; }
        let front = |h: &mut Self| (h.ui.menu.is_some(), h.s.dialog());
        let was = front(self);
        if self.ui.menu.is_some() { self.menu_key(&k, w); } else { self.window_key(&k, w); }
        // Text goes on being typed.
        if front(self) != was && !matches!(k, Key::Text(_) | Key::Backspace) { self.ui.spent = true; self.ui.held = Held::None; }
    }
    fn window_key(&mut self, k: &Key, w: &mut Window) {
        let (stops, m) = (self.ui.stops(), w.key_mods());
        let at = stops.iter().position(|s| s.0 == self.ui.focus);
        let pressable = at.map(|i| stops[i].clone()).filter(|s| !matches!(s.1, Some(Act::Field(_) | Act::List)));
        let space = matches!(k, Key::Text(t) if t == " ");
        if self.focused().is_none() && self.ui.ring && (space || *k == Key::Enter) && let Some((_, Some(a))) = pressable { if !w.key_repeats() { self.act(a, w); } return; }
        if self.edit_key(k, w) { return; }
        // What opens a list of choices also does so by the arrow that leads to it.
        if *k == Key::Down && !m.ctrl && !w.key_repeats() {
            let own = self.focused();
            let of = |f: Field| self.ui.tree.find(&|e| e.key.starts_with("at-") && e.action == Some(Act::Field(f))).map(|e| e.key["at-".len()..].to_owned());
            let key = match own { Some(f) => of(f), None => self.ui.ring.then(|| self.ui.focus.clone()) };
            if let Some((_, Some(a))) = key.and_then(|k| stops.iter().find(|s| s.0 == k)) && matches!(a, Act::Prefixes | Act::More | Act::Form(Part::Runners | Part::Sizes | Part::Rates)) { let a = a.clone(); return self.act(a, w); }
        }
        match k {
            Key::Tab if !m.ctrl => {
                let n = stops.len();
                if n == 0 { return; }
                let to = match at { None => if m.shift { n - 1 } else { 0 }, Some(i) => (i + if m.shift { n - 1 } else { 1 }) % n };
                self.ui.focus = stops[to].0.clone();
                self.ui.ring = true;
                let f = match stops[to].1 { Some(Act::Field(f)) => Some(f), _ => None };
                self.focus(f);
                if let Some(e) = f.and_then(|f| self.edit(f)) { let n = e.text.len(); e.set_selection(0, n); }
                if stops[to].1 == Some(Act::List) && let Some(r) = self.s.rows() && r.at.is_none() && !r.ids.is_empty() { r.go(0); }
                self.show(&stops[to].0);
                return;
            }
            Key::Escape => { if !self.s.key(k, &mut self.ui, w) { self.focus(None); } return; }
            _ => {}
        }
        // Up and down leave the line that's typed in, but left and right don't.
        let page = |ui: &Ui, key: &str| ui.scrolls.get(key).map_or(5, |s| (s.view / ROW) as usize).max(1);
        if !m.ctrl && !m.alt && !(self.focused().is_some() && matches!(k, Key::Left | Key::Right)) && let Some(r) = self.s.rows() {
            let p = page(&self.ui, r.key);
            if r.step(k, p) {
                let (key, i) = (r.key, r.index().unwrap_or(0));
                self.ui.focus = key.into();
                self.ui.ring = true;
                self.focus(None);
                if let Some(s) = self.ui.scrolls.get_mut(key) { s.show(i as f32 * ROW, ROW, 0.0); }
                return;
            }
        }
        if self.s.key(k, &mut self.ui, w) { return; }
        // What scrolls and has nothing to choose.
        let by = match k { Key::Down => 40.0, Key::Up => -40.0, Key::PageDown => 300.0, Key::PageUp => -300.0, Key::Home => -1e9, Key::End => 1e9, _ => return };
        if let Some(e) = self.ui.tree.find(&|e| e.key == "dialog").unwrap_or(&self.ui.tree).find(&|e| e.scroll.is_some()) && let Some(s) = self.ui.scrolls.get_mut(&e.key) { let to = s.at + by; s.to(to); }
    }
    /// Scrolls to what the keys are on.
    fn show(&mut self, key: &str) {
        fn find<'a>(e: &'a El, key: &str, over: Option<&'a El>) -> Option<(&'a El, &'a El)> { if e.key == key { return over.map(|o| (e, o)); } let over = if e.scroll.is_some() { Some(e) } else { over }; e.kids.iter().find_map(|k| find(k, key, over)) }
        let Some((e, o)) = find(&self.ui.tree, key, None) else { return };
        let (y, h, k) = (e.rect[1] - o.rect[1] + o.scroll.unwrap_or(0.0), e.rect[3], o.key.clone());
        if let Some(s) = self.ui.scrolls.get_mut(&k) { s.show(y, h, 24.0); }
    }

    fn act(&mut self, a: Act, w: &mut Window) {
        match a {
            Act::Item(i) => if let Some(m) = self.ui.menu.take() { self.ui.hot.clear(); if let Some(Item::Do { act, on: true, .. }) = m.items.into_iter().nth(i) { self.act(act, w); } },
            Act::Say(t) => self.ui.say(t),
            Act::Window(c) => w.control(c),
            Act::Nothing | Act::List | Act::Bar(_) | Act::Field(_) => {}
            a => self.s.act(a, &mut self.ui, w),
        }
    }

    fn down(&mut self, b: Button, x: f32, y: f32, clicks: u32, w: &mut Window) {
        self.ui.ring = false;
        if self.ui.menu.is_some() && self.ui.menu_at(x, y).is_none() { self.ui.menu = None; self.ui.menus.clear(); if b != Button::Right { return; } }
        // Where there's nothing at the top it moves the window.
        let on = if self.ui.menu_at(x, y).is_some() { Grip::No } else { self.ui.tree.grip_at(x, y, &is_ground) };
        if w.grip(on, b, x, y, clicks) { return self.focus(None); }
        let Some((key, a)) = self.ui.hit(x, y).map(|e| (e.key.clone(), e.action.clone().unwrap())) else { return self.focus(None) };
        let twice = clicks == 2 && self.ui.pressed == key;
        self.ui.pressed = key.clone();
        match (b, a) {
            (Button::Left, Act::Field(f)) => {
                self.focus(Some(f));
                let to = self.byte_under(f, x);
                let shift = w.mods().shift;
                if let Some(e) = self.edit(f) { if clicks == 2 { e.go(to, false); let a = if to == 0 { 0 } else { e.step(false, true) }; let z = e.step(true, true); e.set_selection(a, z); } else if clicks > 2 { let n = e.text.len(); e.set_selection(0, n); } else { e.go(to, shift); } }
                self.ui.held = Held::Text(f);
            }
            (Button::Left, Act::Bar(k)) => { let on = self.ui.hit(x, y).map_or(0.0, |e| y - e.rect[1]); if let Some(s) = self.ui.scrolls.get(&k) { let g = s.grab(on); self.ui.held = Held::Bar(k, g); self.motion(x, y, w); } }
            (Button::Left, a) => {
                if self.ui.menu.is_none() { self.focus(None); }
                if let Act::Row(id) = &a && let Some(r) = self.s.rows() { r.at = Some(id.clone()); r.was = r.index().unwrap_or(0); self.ui.focus = r.key.into(); }
                if twice { self.s.twice(&a, &mut self.ui, w); }
                self.ui.held = Held::On(key, a);
            }
            (Button::Right, a) => {
                if self.ui.menu.is_none() { self.focus(None); }
                if let Act::Row(id) | Act::On(id, _) = &a && let Some(r) = self.s.rows() && r.ids.contains(id) { r.at = Some(id.clone()); r.was = r.index().unwrap_or(0); }
                self.s.right(&a, (x, y), &mut self.ui, w);
            }
            _ => {}
        }
    }
    fn up(&mut self, x: f32, y: f32, w: &mut Window) {
        // Only if it still does what it did when it was pressed.
        if let Held::On(k, a) = std::mem::take(&mut self.ui.held) && self.ui.hit(x, y).is_some_and(|e| e.key == k && e.action.as_ref() == Some(&a)) {
            // The second click of two on a button is one too many, except on what goes back and forth.
            if w.clicks() < 2 || !matches!(a, Act::On(..) | Act::Start | Act::Ok | Act::Update | Act::KillAll(_) | Act::New | Act::Other) { self.act(a, w); }
        }
    }
    fn byte_under(&mut self, f: Field, x: f32) -> usize {
        let tree = std::mem::replace(&mut self.ui.tree, el());
        let r = self.edit(f).and_then(|e| tree.find(&|t| t.field.is_some() && t.action == Some(Act::Field(f))).map(|t| t.byte_at(e, x))).unwrap_or(0);
        self.ui.tree = tree;
        r
    }
    fn motion(&mut self, x: f32, y: f32, w: &mut Window) {
        self.ui.at = Some((x, y));
        // A menu that opened under it doesn't take the light from the keys. The same place may come a little off from there.
        if self.ui.menu.is_some() && self.ui.keyed.is_some_and(|k| (k.0 - x).abs() < 1.0 && (k.1 - y).abs() < 1.0) { return; }
        (self.ui.keyed, self.ui.pointer) = (None, (x, y));
        match &self.ui.held {
            Held::Text(f) => { let f = *f; let to = self.byte_under(f, x); if let Some(e) = self.edit(f) { e.go(to, true); } w.redraw(); }
            Held::Bar(k, grab) => { let top = self.ui.tree.find(&|e| e.key == format!(".bar-{k}")).map_or(0.0, |e| e.rect[1]); if let Some(s) = self.ui.scrolls.get_mut(k) { s.drag(y - top, *grab); } w.redraw(); }
            _ => {
                let (key, text) = self.ui.hit(x, y).map(|e| (e.key.clone(), matches!(e.action, Some(Act::Field(_))))).unwrap_or_default();
                w.set_cursor(if text { Cursor::Text } else { Cursor::Default });
                if key == self.ui.hot { return; }
                self.ui.hot = key;
                if self.ui.menu.is_some() { w.redraw_popups(); } else { w.redraw(); }
            }
        }
    }
    fn wheel(&mut self, dy: f32, wheel: bool, end: bool, w: &mut Window) {
        let Some((x, y)) = self.ui.at else { return };
        let open = self.ui.menus.is_empty() && self.ui.tree.find(&|e| e.key == "dialog").is_some();
        let root = if open { self.ui.tree.find(&|e| e.key == "dialog") } else { None };
        let on = match root { Some(d) => d.hit(x, y, &|e| e.scroll.is_some()), None => self.ui.under(x, y, &|e| e.scroll.is_some()) };
        if let Some(k) = on.map(|e| e.key.clone()) { self.ui.scrolls.entry(k).or_default().wheel(dy, wheel, end); w.redraw(); }
    }
    fn poll(&mut self, w: &mut Window) -> bool {
        let mut any = self.s.poll(&mut self.ui, w);
        if self.ui.restyled.try_iter().last().is_some() { let t = theme::load(); if t != self.ui.theme { self.ui.l = Look::new(&t); self.ui.theme = t; any = true; } }
        let now = Instant::now();
        any |= self.ui.forget_note(now);
        for s in self.ui.scrolls.values_mut() { any |= s.bar.due(now); }
        any
    }

    pub fn build(&mut self, p: &mut Painter, w: f32, h: f32) -> El {
        let (ui, s) = (&self.ui, &mut self.s);
        let whole = || col().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
        let mut root = s.view(ui, p, w, h);
        let d = s.dialog().map(|_| s.dialog_view(ui, p, w, h));
        let veil = if d.is_some() { ui.veil.shown().max(ui.veil.left()) } else { ui.veil.left() };
        if veil > 0.0 { root = root.child(whole().key("veil").fill([0, 0, 0, (89.0 * veil) as u8])); }
        if let Some(e) = ui.dialog.old() { root = root.child(whole().center().child(e)); }
        if let Some(e) = d { root = root.child(whole().center().on_press(Act::Nothing).child(e.shown(ui.dialog.shown()))); }
        let l = &ui.l;
        root = root.children(ui.note_fade.old().map(|e| whole().center_x().child(el().grow(1.0)).child(e).child(el().h(20.0))));
        if let Some((t, ..)) = &ui.note { root = root.child(whole().center_x().child(el().grow(1.0)).child(row().key("note").floats().padding(10.0).px(18.0).radius(12.0).fill(l.menu).border(l.border).shadow(24.0).child(l.t(t.clone()).cut(Cut::Wrap(4)))
            .shown(ui.note_fade.shown())).child(el().h(20.0))); }
        root
    }
    /// Follows what opened and closed. True while some of it is still appearing or going.
    fn fade(&mut self) -> bool {
        let d = self.s.dialog();
        let u = &mut self.ui;
        let (t, hot) = (&u.tree, &u.hot[..]);
        [u.dialog.update(d, |_| "dialog".into(), t, hot), u.veil.update(d.map(|_| 0), |_| "veil".into(), t, hot), u.note_fade.update(u.note.as_ref().map(|n| n.2), |_| "note".into(), t, hot)].contains(&true)
    }
}

/// Takes note of what scrolls and how far it can. True if a list has another height than it was made for.
fn keep(e: &El, ui: &mut Ui) -> bool {
    let mut again = false;
    if e.scroll.is_some() {
        let own = ui.lists.get_mut().iter().find(|l| *l.0 == e.key).map(|l| *l.1);
        let s = ui.scrolls.entry(e.key.clone()).or_default();
        again = own.is_some() && s.view != e.rect[3];
        s.fit(e.rect[3], own.unwrap_or(e.content));
    }
    e.kids.iter().fold(again, |a, k| keep(k, ui) || a)
}

impl<S: Screen> Program for Host<S> {
    fn bars(&self) -> bool { S::BARS }
    fn event(&mut self, e: Event, w: &mut Window) {
        match e {
            Event::Wake | Event::Timer => { if self.poll(w) { w.redraw(); } return; }
            Event::Motion(x, y) => return self.motion(x, y, w),
            Event::Scroll { dy, wheel, end, .. } => return self.wheel(dy, wheel, end, w),
            Event::Leave => { self.ui.at = None; if self.ui.keyed.is_none() { self.ui.hot.clear(); } w.set_cursor(Cursor::Default); }
            Event::Down { button, x, y, clicks } => { self.ui.at = Some((x, y)); self.down(button, x, y, clicks, w); }
            Event::Up { button: Button::Left, x, y } => self.up(x, y, w),
            Event::Key(k) => self.on_key(k, w),
            Event::Preedit(t) => { let f = self.focused().or_else(|| self.s.typing()); let Some(e) = f.and_then(|f| self.edit(f)) else { return }; if e.preedit == t { return; } e.preedit = t; }
            Event::Commit(t) => { if self.ui.menu.is_none() && let Some(f) = self.focused().or_else(|| self.s.typing()) { if let Some(e) = self.edit(f) { e.insert(&t); } self.s.typed(f, &mut self.ui); } }
            Event::Erase(a, b) => if let Some(f) = self.focused().or_else(|| self.s.typing()) { if let Some(e) = self.edit(f) { let c = e.sel.1; e.set_selection(c.saturating_sub(a), c + b); e.insert(""); } self.s.typed(f, &mut self.ui); },
            Event::Data(id, d) => if let Some(i) = self.ui.reads.iter().position(|r| r.0 == id) {
                let f = self.ui.reads.swap_remove(i).1;
                let t = String::from_utf8_lossy(&d.unwrap_or_default()).into_owned();
                if let Some(e) = self.edit(f) { e.insert(t.trim_end_matches(['\n', '\r'])); self.s.typed(f, &mut self.ui); }
            },
            Event::Dismissed(id) => if self.ui.menu.as_ref().is_some_and(|m| m.id == id) { self.ui.menu = None; },
            Event::Close => self.s.close(&mut self.ui, w),
            _ => return,
        }
        self.poll(w);
        w.redraw();
    }

    fn draw(&mut self, p: &mut Painter, w: &mut Window, size: (f32, f32), k: f32) {
        self.ui.k = k;
        self.ui.frame = w.bar();
        self.ui.frames += 1;
        if self.ui.family != self.ui.theme.font { if !self.ui.family.is_empty() { p.fonts = Fonts::new(&self.ui.theme.font); p.forget(); } self.ui.family = self.ui.theme.font.clone(); }
        let (pw, ph) = (size.0 / k, size.1 / k);
        // Every one of them, so no `any`.
        if self.ui.scrolls.values_mut().filter_map(|s| s.glide().then_some(())).count() > 0 { w.redraw(); }
        if self.fade() { w.redraw_briefly(); }
        let held = match &self.ui.held { Held::Bar(k, _) => Some(k.clone()), Held::None => self.ui.hot.strip_prefix(".bar-").map(Into::into), _ => None };
        for (n, s) in &mut self.ui.scrolls { let at = s.at; s.bar.update(at, held.as_ref() == Some(n)); }
        let make = |h: &mut Self, p: &mut Painter| {
            let mut t = h.build(p, pw, ph);
            t.layout(p, k, [0.0, 0.0, pw, ph]);
            if keep(&t, &mut h.ui) { t = h.build(p, pw, ph); t.layout(p, k, [0.0, 0.0, pw, ph]); keep(&t, &mut h.ui); }
            t
        };
        let mut tree = make(self, p);
        // The first frame and a dialog are in more of a hurry than their pictures, but not by much.
        if (self.ui.frames == 1 || self.ui.dialog.fresh()) && self.s.wait(Duration::from_millis(40)) { tree = make(self, p); }
        let live: Vec<String> = { fn go(e: &El, v: &mut Vec<String>) { if e.scroll.is_some() { v.push(e.key.clone()); } for k in &e.kids { go(k, v); } } let mut v = vec!["menu".to_owned()]; go(&tree, &mut v); v };
        self.ui.scrolls.retain(|k, _| live.contains(k));
        if let Some((x, y)) = self.ui.at && matches!(self.ui.held, Held::None) && self.ui.menu.is_none() { self.ui.hot = tree.hit(x, y, &|e| e.action.is_some()).map(|e| e.key.clone()).unwrap_or_default(); }
        for (n, s) in &self.ui.scrolls { if s.bar.moving() { w.redraw_briefly(); } else if s.bar.held() != (self.ui.hot == format!(".bar-{n}") || matches!(&self.ui.held, Held::Bar(k, _) if k == n)) && s.handle().is_some() { w.redraw(); } }
        tree.paint(p, k, if self.ui.menu.is_some() { "" } else { &self.ui.hot }, matches!(self.ui.held, Held::On(..)));
        self.ui.tree = tree;
        self.paint_ring(p, k);
        let ime = self.focused().or_else(|| self.s.typing()).filter(|_| self.ui.menu.is_none());
        w.set_ime(ime.and_then(|f| self.ui.tree.find(&|e| e.field.is_some() && e.action == Some(Act::Field(f)))).and_then(|e| e.field.as_ref()).map(|f| f.caret));
        let now = Instant::now();
        for t in self.ui.scrolls.values().filter_map(|s| s.bar.next()).chain(self.ui.note.as_ref().and_then(|n| n.1)) { w.wake_after(t.saturating_duration_since(now)); }
        let t = std::mem::replace(&mut self.ui.tree, el());
        self.s.laid(&t, w);
        self.ui.tree = t;
    }

    fn popups(&mut self) -> Vec<Popup> {
        let v: Vec<Popup> = self.ui.menu.iter().map(|m| Popup { id: m.id, at: m.at, side: Side::Below, size: (m.wide, height(&m.items).min(ITEM * 9.5 + EDGE)) }).collect();
        if v.is_empty() { self.ui.keyed = None; }
        self.ui.menus.retain(|n| v.iter().any(|p| p.id == n.0));
        v
    }
    fn draw_popup(&mut self, id: u64, p: &mut Painter, w: &mut Window, place: [f32; 4], k: f32) {
        let old = std::mem::replace(&mut self.ui.k, k);
        if self.ui.scrolls.get_mut("menu").is_some_and(Scroll::glide) { w.redraw_popups(); }
        let mut e = self.ui.menu.as_ref().map_or_else(el, |m| self.ui.menu_view(m, place[3]));
        e.layout(p, k, [AROUND, AROUND, place[2], place[3]]);
        if keep(&e, &mut self.ui) || self.ui.fresh.take() {
            // Only now it's known how much of it is in sight.
            if self.ui.keyed.is_some() && let Some(i) = self.ui.hot.strip_prefix("item-").and_then(|i| i.parse().ok()) { self.ui.light(i); w.redraw_popups(); }
        }
        self.ui.menus.retain(|n| n.0 != id);
        self.ui.menus.push((id, place, e));
        if let Some((x, y)) = self.ui.at && self.ui.keyed.is_none() && matches!(self.ui.held, Held::None) { self.ui.hot = self.ui.hit(x, y).map(|e| e.key.clone()).unwrap_or_default(); }
        self.ui.menus[0].2.paint(p, k, &self.ui.hot, matches!(self.ui.held, Held::On(..)));
        self.ui.k = old;
    }
    fn idle(&mut self) { qingqi::memory::release(); }
}
impl<S: Screen> Host<S> {
    /// Around what the keys are on. A list shows that itself, and so does a text field.
    fn paint_ring(&mut self, p: &mut Painter, k: f32) {
        if !self.ui.ring || self.ui.menu.is_some() { return; }
        let key = match self.s.rows() { Some(r) if r.key == self.ui.focus => match (&r.at, r.buttons) { (Some(i), n) if n > 0 => format!(".on-{i}-{}", r.on), _ => return }, _ => self.ui.focus.clone() };
        fn find(e: &El, key: &str, clip: [f32; 4]) -> Option<([f32; 4], [f32; 4])> {
            let r = e.rect;
            if e.key == key && !matches!(e.action, Some(Act::Field(_))) { return Some((r, clip)); }
            let clip = if e.scroll.is_some() { [clip[0].max(r[0]), clip[1].max(r[1]), clip[2].min(r[0] + r[2]), clip[3].min(r[1] + r[3])] } else { clip };
            e.kids.iter().find_map(|k| find(k, key, clip))
        }
        let root = self.ui.tree.find(&|e| e.key == "dialog").unwrap_or(&self.ui.tree);
        let Some((r, c)) = find(root, &key, [0.0, 0.0, 1e6, 1e6]) else { return };
        let old = p.clip;
        p.clip = [old[0].max(c[0] * k), old[1].max(c[1] * k), old[2].min(c[2] * k), old[3].min(c[3] * k)];
        let r = [r[0] - 3.0, r[1] - 3.0, r[2] + 6.0, r[3] + 6.0].map(|v| (v * k).round());
        p.outline(r, 13.0 * k, (2.0 * k).round(), self.ui.l.accent);
        p.clip = old;
    }
}

/// The words for leaving something as it is.
pub fn cancel() -> &'static str { t("取消", "Cancel") }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrows_skip_what_cant_be_chosen() {
        let v = [item("a", Act::Ok).only_if(false), item("b", Act::Ok), Item::Line, item("c", Act::Ok)];
        assert_eq!([next(&v, None, 1), next(&v, Some(1), 1), next(&v, Some(3), 1), next(&v, None, -1), next(&v, Some(1), -1)], [Some(1), Some(3), Some(1), Some(3), Some(3)]);
        assert_eq!((next(&[], None, 1), next(&[Item::Line], None, -1)), (None, None));
    }
    #[test]
    #[ignore = "looks into the home folder, and writes there"]
    fn what_goes_on_is_said_until_it_ends() {
        let mut u = Ui::new(theme::load(), Waker::idle());
        let said = |u: &Ui| u.note.as_ref().map(|n| n.0.clone());
        let later = Instant::now() + Duration::from_secs(60);
        u.going_on(Some("deleting"));
        assert!(!u.forget_note(later) && said(&u).as_deref() == Some("deleting"));
        u.say("saved");
        assert!(said(&u).as_deref() == Some("saved") && u.forget_note(later) && said(&u).as_deref() == Some("deleting"));
        u.going_on(None);
        assert_eq!(said(&u), None);
        // What's said for a moment has its moment.
        u.going_on(Some("deleting"));
        u.say("saved");
        u.going_on(None);
        assert!(said(&u).as_deref() == Some("saved") && u.forget_note(later) && said(&u).is_none());
    }
    #[test]
    fn what_was_chosen_stays() {
        let v = |s: &str| s.split(' ').filter(|s| !s.is_empty()).map(Into::into).collect::<Vec<String>>();
        let mut r = Rows::new("list", 2);
        r.set(v("a b c"));
        assert_eq!(r.at, None);
        r.go(1);
        r.set(v("x a b c"));
        assert_eq!(r.index(), Some(2));
        r.set(v("x a c"));
        assert_eq!(r.at.as_deref(), Some("c"));
        let mut e = Rows::new("list", 1).exact();
        e.set(v("a b c"));
        e.go(1);
        e.set(v("a c"));
        assert_eq!(e.at, None);
        r.set(v(""));
        assert_eq!((r.at.clone(), r.step(&Key::Down, 5)), (None, false));
        r.set(v("a b"));
        assert!(r.step(&Key::Up, 5) && r.at.as_deref() == Some("b") && r.step(&Key::Right, 5) && r.on == 1 && r.step(&Key::PageUp, 5) && r.index() == Some(0));
    }
}
