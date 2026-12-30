//! What the launcher says while it prepares a program's start, line by line, as `shorin-proton-wrapper --help-full` describes.
//! It's run with a pipe for that, and what it says becomes a list of steps and how far all of it is.

use std::io::{BufRead, BufReader, PipeReader};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::procs::Group;
use crate::text::{t, zh};

/// In the order they're done.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Step { GetRunner, PutRunner, GetRuntime, PutRuntime, Prefix, Vcredist }
/// Why a step couldn't be done. `Cut` is for a launcher that's gone without a word.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Why { Offline, Network, Server, Limited, Checksum, Space, Permission, Failed, Cut }
#[derive(Clone, PartialEq, Debug)]
pub enum Said { Runner(String), Steps(Vec<Step>), At(Step, u64, u64), Done(Step), Skip(Step, Why), Wait(For), Waited, Error(Step, Why, Option<PathBuf>), Ready }

impl Step {
    fn of(s: &str) -> Option<Self> { Some(match s { "download-runner" => Step::GetRunner, "extract-runner" => Step::PutRunner, "download-runtime" => Step::GetRuntime, "extract-runtime" => Step::PutRuntime, "create-prefix" => Step::Prefix, "install-vcredist" => Step::Vcredist, _ => return None }) }
    /// About how many seconds it takes, next to the others.
    fn weight(self) -> f32 { match self { Step::GetRunner => 45.0, Step::PutRunner => 15.0, Step::GetRuntime => 17.0, Step::PutRuntime => 5.0, Step::Prefix => 10.0, Step::Vcredist => 14.0 } }
    pub fn loads(self) -> bool { matches!(self, Step::GetRunner | Step::GetRuntime) }
    /// Downloading and unpacking the runtime are in one row, one after the other.
    fn beside(self, o: Step) -> bool { self == o || matches!((self, o), (Step::GetRuntime, Step::PutRuntime) | (Step::PutRuntime, Step::GetRuntime)) }
    fn label(self, runner: &str) -> String {
        match self {
            Step::GetRunner => if zh() { format!("下载 {runner}") } else { format!("Download {runner}") },
            Step::PutRunner => if zh() { format!("解压 {runner}") } else { format!("Extract {runner}") },
            Step::GetRuntime => t("下载 Steam 运行时", "Download Steam Runtime").into(),
            Step::PutRuntime => t("解压 Steam 运行时", "Extract Steam Runtime").into(),
            Step::Prefix => t("创建运行环境", "Create runtime environment").into(),
            Step::Vcredist => t("安装 VC++ 运行库", "Install VC++ runtime").into(),
        }
    }
}
impl Why {
    fn of(s: &str) -> Self { match s { "offline" => Why::Offline, "network" => Why::Network, "server" => Why::Server, "limited" => Why::Limited, "checksum" => Why::Checksum, "space" => Why::Space, "permission" => Why::Permission, _ => Why::Failed } }
    pub fn words(self) -> &'static str {
        match self {
            Why::Offline => t("网络连接失败", "No connection"), Why::Network => t("网络中断", "Connection lost"), Why::Server => t("服务器出错", "Server error"), Why::Limited => t("访问太频繁，请稍后再试", "Too many requests, try again later"), Why::Checksum => t("文件校验失败", "Checksum mismatch"),
            Why::Space => t("磁盘空间不足", "Disk full"), Why::Permission => t("没有写入权限", "No write permission"), Why::Failed => t("失败", "Failed"), Why::Cut => t("意外中断", "Interrupted"),
        }
    }
}

/// A download that has got nothing for so long says so.
const QUIET: Duration = Duration::from_secs(5);
/// What a lost connection still leaves behind: the rest of what had come is only written when the attempt ends.
const REST: u64 = 64 << 10;
/// How far a step may be said to be that isn't measured.
const MOST: f32 = 0.95;
/// What another start is at.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum For { Download, Prefix }
impl For { fn label(self) -> &'static str { match self { For::Download => t("等待其他下载完成", "Waiting for another download"), For::Prefix => t("等待运行环境就绪", "Waiting for the runtime environment") } } }

/// None for what a later launcher may say besides.
pub fn read(line: &str) -> Option<Said> {
    let (what, rest) = line.split_once(' ').unwrap_or((line, ""));
    let mut f = rest.splitn(3, ' ');
    let mut step = || Step::of(f.next()?);
    Some(match what {
        "runner" => Said::Runner(rest.chars().filter(|c| !c.is_control()).collect()),
        "steps" => Said::Steps(rest.split(' ').filter_map(Step::of).collect()),
        "step" => Said::At(step()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?),
        "done" => Said::Done(step()?),
        "skip" => Said::Skip(step()?, Why::of(f.next().unwrap_or(""))),
        "error" => Said::Error(step()?, Why::of(f.next().unwrap_or("")), f.next().filter(|l| !l.is_empty()).map(Into::into)),
        "wait" => Said::Wait(if rest == "prefix" { For::Prefix } else { For::Download }), "waited" => Said::Waited, "ready" => Said::Ready,
        _ => return None,
    })
}

/// Starts the launcher as a group of its own, and gives what it says.
pub fn start(c: &mut Command) -> std::io::Result<(Group, PipeReader)> {
    let (from, to) = std::io::pipe()?;
    let fd = to.as_raw_fd();
    c.env("SHORIN_PROTON_WRAPPER_PROGRESS_FD", fd.to_string());
    // SAFETY: only makes a call that's allowed there. The descriptor is open until the child has started.
    unsafe { c.pre_exec(move || if libc::fcntl(fd, libc::F_SETFD, 0) < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }); }
    Ok((Group::start(c)?, from))
}
/// Gives each thing that's said to `f`, until there's no more or it's had enough.
pub fn listen(from: PipeReader, mut f: impl FnMut(Said) -> bool) {
    for l in BufReader::new(from).split(b'\n') { let Ok(l) = l else { return }; if let Some(s) = read(&String::from_utf8_lossy(&l)) && !f(s) { return; } }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State { Waits, Now, Done, Skipped, Bad(Why) }
struct Item { step: Step, state: State, at: (u64, u64), /** When more of it last came. */ news: Instant, /** How far it's said to be, and since when. */ shown: (f32, Instant) }
/// It waits for another start, or did, after a step or before all of them.
struct Wait { what: For, state: State, after: Option<Step> }
impl Item {
    fn measured(&self) -> f32 { if self.at.1 > 0 { self.at.0 as f32 / self.at.1 as f32 } else { 0.0 } }
    /// How far it is. For most of the time of some there's nothing to measure, so those go on, slower and slower.
    fn share(&self, now: Instant) -> f32 {
        let (from, since) = self.shown;
        let gone = now.duration_since(since).as_secs_f32();
        let m = self.measured();
        // Towards what, and how fast. The installers are two, of which each is half of what's left. What's downloaded before them is measured, and between 0 and the half.
        let (most, pace) = match self.step {
            _ if self.at.1 == 0 => return m,
            Step::Prefix => (MOST, self.step.weight()),
            Step::Vcredist if m == 0.0 || m >= 0.5 => ((1.0 + m) / 2.0, self.step.weight() / 4.0),
            _ => return m,
        };
        from + (most - from).max(0.0) * (1.0 - (-gone / pace).exp())
    }
}
/// A line of the list.
#[derive(PartialEq, Debug)]
pub struct Row { /** Of this row alone, wherever it is. */ pub id: usize, pub label: String, pub state: State, pub value: String }

/// All that's to be done, and how far it is.
#[derive(Default)]
pub struct Progress { runner: String, items: Vec<Item>, /** It never goes back. */ most: f32, waits: Vec<Wait>, pub ready: bool, pub bad: Option<(Step, Why)>, pub log: Option<PathBuf> }
impl Progress {
    /// Whether there's nothing to tell, as far as it has got.
    pub fn is_empty(&self) -> bool { self.items.is_empty() && !self.waits() }
    pub fn waits(&self) -> bool { self.waits.iter().any(|w| w.state == State::Now) }
    fn waited(&mut self) { for w in &mut self.waits { w.state = State::Done; } }
    /// Whether it's known how much there is to do.
    pub fn counts(&self) -> bool { !self.items.is_empty() }
    /// Whether nothing is left that anybody knows of.
    pub fn is_done(&self) -> bool { self.ready || !self.waits() && self.counts() && self.items.iter().all(|i| matches!(i.state, State::Done | State::Skipped)) }
    fn set(&mut self, step: Step, state: State) { self.waited(); if let Some(i) = self.items.iter_mut().find(|i| i.step == step) { i.state = state; } }
    pub fn take(&mut self, s: Said) {
        let now = Instant::now();
        self.most = self.most.max(self.part(now));
        match s {
            Said::Runner(n) => self.runner = n,
            Said::Steps(v) => {
                // Another try: what isn't named any more has been done.
                for i in &mut self.items { i.state = match (v.contains(&i.step), i.state) { (false, State::Skipped) => State::Skipped, (false, _) => State::Done, (true, State::Bad(_)) => State::Waits, (true, s) => s }; }
                for step in v { if self.items.iter().all(|i| i.step != step) { self.items.push(Item { step, state: State::Waits, at: (0, 0), news: now, shown: (0.0, now) }); } }
                self.items.sort_by_key(|i| i.step);
            }
            Said::At(step, done, all) => {
                // What came before that and never began has been done by another start.
                for i in &mut self.items { if i.step < step && i.state == State::Waits { i.state = State::Done; } }
                let begins = self.items.iter().any(|i| i.step == step && i.state != State::Now);
                self.set(step, State::Now);
                if let Some(i) = self.items.iter_mut().find(|i| i.step == step) {
                    // Another attempt doesn't know yet how much it is.
                    let all = if all == 0 && !begins { i.at.1 } else { all };
                    let done = if !begins && step.loads() && now.duration_since(i.news) >= QUIET && (i.at.0..=i.at.0 + REST).contains(&done) { i.at.0 } else { done };
                    let at = (if all > 0 { done.min(all) } else { done }, all);
                    if begins || at.0 > i.at.0 { i.news = now; }
                    if i.at != at || begins { i.shown = (if begins { 0.0 } else { i.share(now) }, now); i.at = at; i.shown.0 = i.shown.0.max(i.measured()); }
                }
            }
            Said::Done(s) => self.set(s, State::Done),
            Said::Skip(s, _) => {
                self.set(s, State::Skipped);
                // What couldn't be downloaded isn't unpacked either.
                if s == Step::GetRuntime { self.set(Step::PutRuntime, State::Skipped); }
            }
            Said::Wait(what) => {
                let after = self.items.iter().rev().find(|i| matches!(i.state, State::Done | State::Skipped)).map(|i| i.step);
                match self.waits.iter_mut().find(|w| w.what == what && w.after == after) { Some(w) => w.state = State::Now, None => self.waits.push(Wait { what, state: State::Now, after }) }
            }
            Said::Waited => self.waited(),
            Said::Error(s, w, log) => { self.set(s, State::Bad(w)); (self.bad, self.log) = (Some((s, w)), log); }
            Said::Ready => { self.waited(); self.ready = true; }
        }
        self.most = self.most.max(self.part(now));
    }
    /// The launcher is gone. Whether that leaves something undone.
    pub fn gone(&mut self) -> bool {
        if self.bad.is_some() { return true; }
        if self.is_done() { return false; }
        let step = self.items.iter().find(|i| i.state == State::Now).or_else(|| self.items.iter().find(|i| i.state == State::Waits)).map(|i| i.step);
        if let Some(s) = step { self.take(Said::Error(s, Why::Cut, None)); }
        step.is_some()
    }
    pub fn again(&mut self) { (self.bad, self.log, self.ready) = (None, None, false); self.waited(); for i in &mut self.items { if let State::Bad(_) = i.state { (i.state, i.at) = (State::Waits, (0, 0)); } } }
    fn part(&self, now: Instant) -> f32 {
        let all: f32 = self.items.iter().map(|i| i.step.weight()).sum();
        let have: f32 = self.items.iter().map(|i| i.step.weight() * match i.state { State::Done | State::Skipped => 1.0, State::Waits => 0.0, State::Now => i.share(now), State::Bad(_) => i.measured() }).sum();
        if all > 0.0 { have / all } else { 0.0 }
    }
    /// Up to 1, which it only is when the program starts: until then there may be more to do.
    pub fn whole(&self) -> f32 { if self.ready { 1.0 } else { self.most.max(self.part(Instant::now())).min(0.99) } }
    pub fn percent(&self) -> String { format!("{}%", (self.whole() * 100.0) as u32) }
    pub fn rows(&self) -> Vec<Row> {
        let mut v: Vec<Row> = vec![];
        let now = Instant::now();
        let waits = |v: &mut Vec<Row>, on: &dyn Fn(Option<Step>) -> bool| v.extend(self.waits.iter().enumerate().filter(|(_, w)| on(w.after)).map(|(i, w)| Row { id: Step::Vcredist as usize + 1 + i, label: w.what.label().into(), state: if self.ready { State::Done } else { w.state }, value: String::new() }));
        waits(&mut v, &|a| a.is_none());
        let mut n = 0;
        while n < self.items.len() {
            let both = self.items.get(n + 1).filter(|o| o.step != self.items[n].step && o.step.beside(self.items[n].step));
            // The one of the two that's of interest.
            let i = both.filter(|_| matches!(self.items[n].state, State::Done | State::Skipped)).unwrap_or(&self.items[n]);
            let state = if self.ready && !matches!(i.state, State::Skipped) { State::Done } else if i.state == State::Waits && i.step != self.items[n].step { State::Now } else { i.state };
            let value = match i.state { State::Now if i.step.loads() => if now.duration_since(i.news) < QUIET { size(i.at.0, i.at.1) } else { t("没有收到数据", "No data received").into() }, State::Now if i.at.1 > 0 => format!("{}%", (i.share(now) * 100.0 + 0.001) as u32), State::Skipped => t("已跳过", "Skipped").into(), State::Bad(w) => w.words().into(), _ => String::new() };
            // The other half has no name of its own once it's all over.
            let step = if state == State::Done || state == State::Waits { self.items[n].step } else { i.step };
            v.push(Row { id: self.items[n].step as usize, label: step.label(&self.runner), state, value });
            let own = [Some(self.items[n].step), both.map(|b| b.step)];
            waits(&mut v, &|a| a.is_some() && own.contains(&a));
            n += 1 + usize::from(both.is_some());
        }
        v
    }
    /// What it's doing now, for where there's room for one line only.
    pub fn now(&self) -> Option<Row> { self.rows().into_iter().find(|r| r.state == State::Now) }
}
/// As a download shows it, in the unit of the whole.
fn size(done: u64, all: u64) -> String {
    let mb = |n: u64| { let n = n as f64 / 1e6; if all.max(done) < 10_000_000 { format!("{n:.1}") } else { format!("{n:.0}") } };
    if all > 0 { format!("{} / {} MB", mb(done), mb(all)) } else if done > 0 { format!("{} MB", mb(done)) } else { String::new() }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    pub fn told(lines: &str) -> Progress { let mut p = Progress::default(); tell(&mut p, lines); p }
    fn tell(p: &mut Progress, lines: &str) { for l in lines.lines() { if let Some(s) = read(l.trim()) { p.take(s); } } }
    fn states(p: &Progress) -> Vec<State> { p.rows().iter().map(|r| r.state).collect() }
    use State::*;
    const ALL: &str = "steps download-runner extract-runner download-runtime extract-runtime create-prefix install-vcredist\nrunner WE-Proton\n";

    #[test]
    fn what_can_be_read() {
        assert_eq!(read("error create-prefix space /a b/c d.log"), Some(Said::Error(Step::Prefix, Why::Space, Some("/a b/c d.log".into()))));
        assert_eq!(read("error create-prefix failed "), Some(Said::Error(Step::Prefix, Why::Failed, None)));
        assert_eq!(read("step download-runner 5 0"), Some(Said::At(Step::GetRunner, 5, 0)));
        assert_eq!(read("steps a create-prefix  b"), Some(Said::Steps(vec![Step::Prefix])));
        for l in ["", " ", "step", "step download-runner", "step download-runner -1 2", "step x 1 2", "later on", "done", "error"] { assert_eq!(read(l), None, "{l}"); }
    }
    #[test]
    fn it_never_goes_back() {
        let (mut p, mut last) = (told(ALL), 0.0);
        for l in "step download-runner 0 0\nstep download-runner 50 100\nstep download-runner 10 100\ndone download-runner\nstep extract-runner 0 9\nerror extract-runner checksum /l\nagain\nsteps download-runner extract-runner download-runtime extract-runtime create-prefix install-vcredist\nstep download-runner 1 100\nstep download-runner 99 100\ndone download-runner\ndone extract-runner\nskip download-runtime offline\nstep create-prefix 700 506\ndone create-prefix\nsteps download-runner extract-runner create-prefix install-vcredist later\nstep install-vcredist 500 1000".lines() {
            if l == "again" { p.again(); } else { tell(&mut p, l); }
            assert!(p.whole() >= last && p.whole() < 1.0, "{l}: {} after {last}", p.whole());
            last = p.whole();
        }
        tell(&mut p, "done install-vcredist");
        assert!(p.whole() >= last && p.whole() < 1.0);
        tell(&mut p, "ready");
        assert_eq!((p.whole(), p.percent()), (1.0, "100%".into()));
    }
    #[test]
    fn the_runtime_is_one_row() {
        let mut p = told(ALL);
        assert_eq!(states(&p), [Waits; 5]);
        tell(&mut p, "step download-runner 65000000 178000000");
        assert_eq!((p.rows()[0].value.as_str(), p.now().unwrap().label.ends_with("WE-Proton")), ("65 / 178 MB", true));
        tell(&mut p, "done download-runner\ndone extract-runner\nstep download-runtime 5000000 9000000");
        let (load, put) = (Step::GetRuntime.label(""), Step::PutRuntime.label(""));
        assert_eq!((p.rows()[2].label.clone(), p.rows()[2].value.as_str()), (load.clone(), "5.0 / 9.0 MB"));
        tell(&mut p, "done download-runtime");
        assert_eq!((p.rows()[2].label.clone(), p.rows()[2].state), (put.clone(), Now));
        tell(&mut p, "step extract-runtime 1 2");
        assert_eq!((p.rows()[2].label.clone(), p.rows()[2].value.as_str()), (put, "50%"));
        tell(&mut p, "done extract-runtime\nstep create-prefix 1 0");
        assert_eq!((p.rows()[2].label.clone(), states(&p)), (load, vec![Done, Done, Done, Now, Waits]));
    }
    #[test]
    fn skipped_waited_for_and_not_needed() {
        let mut p = told("wait download");
        assert!(!p.is_empty() && !p.is_done() && !p.counts() && p.now().unwrap().label == For::Download.label());
        tell(&mut p, "waited");
        assert!(p.is_empty() && !p.is_done() && p.whole() == 0.0);
        tell(&mut p, "ready");
        assert!(p.is_done() && p.whole() == 1.0 && !p.gone());
        let mut p = told(ALL);
        assert_eq!(states(&p), [Waits; 5]);
        tell(&mut p, "done download-runner\ndone extract-runner\nwait download");
        assert_eq!(states(&p), [Done, Done, Now, Waits, Waits, Waits]);
        tell(&mut p, "waited");
        assert_eq!(states(&p), [Done, Done, Done, Waits, Waits, Waits]);
        // It stands where the waiting was.
        let mut p = told(&format!("{ALL}done download-runner\ndone extract-runner\nwait download\nwaited\ndone download-runtime\ndone extract-runtime\nwait prefix"));
        assert_eq!(states(&p), [Done, Done, Done, Done, Now, Waits, Waits]);
        assert_eq!((p.rows()[2].label.as_str(), p.rows()[4].label.as_str()), (For::Download.label(), For::Prefix.label()));
        tell(&mut p, "waited\nwait prefix");
        assert_eq!(p.rows().len(), 7);
        let mut ids: Vec<_> = p.rows().iter().map(|r| r.id).collect();
        ids.sort(); ids.dedup();
        assert_eq!(ids.len(), 7);
        let mut p = told(&format!("{ALL}done download-runner\ndone extract-runner"));
        tell(&mut p, "skip download-runtime offline\nstep create-prefix 1 2");
        assert_eq!(states(&p), [Done, Done, Skipped, Now, Waits]);
        assert_eq!(states(&told(&format!("{ALL}done download-runner\ndone extract-runner\nstep create-prefix 1 2"))), [Done, Done, Done, Now, Waits]);
        tell(&mut p, "ready");
        assert_eq!((states(&p), p.whole()), (vec![Done, Done, Skipped, Done, Done], 1.0));
        assert!(!p.gone());
    }
    #[test]
    fn time_goes_by() {
        let past = |p: &mut Progress, s: u64| for i in &mut p.items { i.news -= Duration::from_secs(s); i.shown.1 -= Duration::from_secs(s); };
        let mut p = told(&format!("{ALL}step download-runner 55000000 392000000"));
        past(&mut p, 4);
        assert_eq!(p.rows()[0].value, "55 / 392 MB");
        past(&mut p, 1);
        assert_eq!(p.rows()[0].value, t("没有收到数据", "No data received"));
        // The rest of the first attempt gets written.
        tell(&mut p, "step download-runner 55002048 392000000");
        assert_eq!(p.rows()[0].value, t("没有收到数据", "No data received"));
        // Another attempt has begun, which isn't yet to have got anything.
        tell(&mut p, "step download-runner 55000000 0");
        assert_eq!(p.rows()[0].value, t("没有收到数据", "No data received"));
        tell(&mut p, "step download-runner 55000000 392000000\nstep download-runner 0 392000000");
        assert_eq!(p.rows()[0].value, t("没有收到数据", "No data received"));
        tell(&mut p, "step download-runner 55000000 0\nstep download-runner 56000000 0");
        assert_eq!(p.rows()[0].value, "56 / 392 MB");
        // Two installers, with nothing to be known in between.
        let mut p = told("steps install-vcredist\nstep install-vcredist 0 1000");
        let mut last = 0.0;
        for (says, most) in [("step install-vcredist 0 1000", 0.5), ("step install-vcredist 500 1000", 0.75)] {
            tell(&mut p, says);
            for _ in 0..5 { past(&mut p, 2); let s = p.items[0].share(Instant::now()); assert!(s > last && s < most, "{s} after {last}"); last = s; }
            assert!(last > most - 0.1);
        }
        // A download that's slow doesn't run ahead.
        let mut p = told("steps install-vcredist\nstep install-vcredist 0 0\nstep install-vcredist 1 1000");
        for (says, shown) in [("step install-vcredist 5 1000", 0.005), ("step install-vcredist 499 1000", 0.499)] { tell(&mut p, says); past(&mut p, 30); assert_eq!(p.items[0].share(Instant::now()), shown); }
        // More may turn up when all seems done.
        let mut p = told("steps create-prefix\ndone create-prefix");
        let whole = p.whole();
        assert!(whole < 1.0);
        tell(&mut p, "steps install-vcredist");
        assert_eq!(p.whole(), whole);
        tell(&mut p, "done install-vcredist\nready");
        assert_eq!(p.whole(), 1.0);
        let mut p = told("steps create-prefix install-vcredist\nstep create-prefix 52 100");
        let (mut last, mut whole, mut steps) = (0.52, p.whole(), vec![]);
        for _ in 0..12 { past(&mut p, 3); let s = p.items[0].share(Instant::now()); assert!(s > last && s < MOST && p.whole() > whole, "{s} after {last}"); steps.push(s - last); (last, whole) = (s, p.whole()); }
        assert!(steps.windows(2).all(|w| w[1] < w[0]) && last > 0.9, "{steps:?}");
        tell(&mut p, "step create-prefix 53 100");
        assert!(p.items[0].share(Instant::now()) >= last);
        tell(&mut p, "step create-prefix 98 100");
        assert_eq!(p.rows()[0].value, "98%");
        past(&mut p, 60);
        assert_eq!(p.rows()[0].value, "98%");
        tell(&mut p, "error create-prefix failed ");
        assert!(p.whole() >= whole);
    }
    #[test]
    fn a_launcher_that_is_gone() {
        assert!(!told("").gone() && !told("steps create-prefix\ndone create-prefix").gone());
        let mut p = told("steps create-prefix install-vcredist\nstep create-prefix 1 2");
        assert!(p.gone());
        assert_eq!((states(&p), p.bad), (vec![Bad(Why::Cut), Waits], Some((Step::Prefix, Why::Cut))));
        p.again();
        tell(&mut p, "steps install-vcredist");
        assert_eq!((states(&p), p.bad), (vec![Done, Waits], None));
    }
    #[test]
    fn steps_that_come_later() {
        let mut p = told("steps create-prefix install-vcredist");
        tell(&mut p, "steps download-runtime extract-runtime create-prefix install-vcredist");
        assert_eq!(p.items.iter().map(|i| i.step).collect::<Vec<_>>().len(), 4);
        let mut q = told("steps create-prefix\ndone create-prefix");
        tell(&mut q, "steps create-prefix install-vcredist");
        assert_eq!(states(&q), [Done, Waits]);
    }
    #[test]
    fn said_through_a_pipe() {
        let (g, from) = start(Command::new("sh").args(["-c", "eval \"echo done create-prefix >&$SHORIN_PROTON_WRAPPER_PROGRESS_FD; echo odd >&$SHORIN_PROTON_WRAPPER_PROGRESS_FD; echo ready >&$SHORIN_PROTON_WRAPPER_PROGRESS_FD\""])).unwrap();
        let mut v = vec![];
        listen(from, |s| { v.push(s); true });
        assert_eq!((v, g.wait()), (vec![Said::Done(Step::Prefix), Said::Ready], true));
    }
}
