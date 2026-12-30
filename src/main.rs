//! The windows of shorin-proton-wrapper: what's in a prefix, and how to run a program. Which one it is depends on the name it's started by.

mod apps;
mod bus;
mod conf;
mod configure;
mod dirs;
mod exe;
mod export;
mod form;
mod hash;
mod icons;
mod image;
mod lnk;
mod manager;
mod notify;
mod paths;
mod portal;
mod prefix;
mod prepare;
mod procs;
mod progress;
mod remove;
mod runners;
mod single;
mod text;
mod ui;
mod words;

use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use qingqi::window::run;

use crate::text::t;
use crate::ui::{Host, Ui};

fn help(configure: bool) -> &'static str {
    if configure { t("\
运行 Windows 程序

用法：
  shorin-proton-wrapper-configure [选项] <程序>

选项：
  -h, --help     显示这份帮助
  -V, --version  显示版本
  --             后面的内容当作程序，用于以 - 开头的名字
", "\
Run Windows Software

Usage:
  shorin-proton-wrapper-configure [option] <program>

Options:
  -h, --help     Show this help
  -V, --version  Show the version
  --             What follows is the program, for names that begin with -
") } else { t("\
Windows 程序管理器

用法：
  shorin-proton-wrapper-manager [选项]
  shorin-proton-wrapper-manager --run <参数>...

选项：
  --run          用这些参数运行 shorin-proton-wrapper，需要准备运行环境时显示进度
  -h, --help     显示这份帮助
  -V, --version  显示版本
", "\
Proton Wrapper Manager

Usage:
  shorin-proton-wrapper-manager [option]
  shorin-proton-wrapper-manager --run <argument>...

Options:
  --run          Run shorin-proton-wrapper with these arguments, and show the
                 progress if the runtime environment has to be prepared
  -h, --help     Show this help
  -V, --version  Show the version
") }
}

fn main() {
    qingqi::set_name("shorin-proton-wrapper");
    // Corners are parts of circles.
    qingqi::design::set(qingqi::design::Design { smoothing: 0.0, ..Default::default() });
    let mut args = std::env::args_os();
    let own = args.next().map(|a| paths::name(Path::new(&a))).unwrap_or_default();
    let configure = own.ends_with("configure");
    let name = if configure { "shorin-proton-wrapper-configure" } else { "shorin-proton-wrapper-manager" };
    let mut file = args.next().filter(|f| !f.is_empty());
    match file.as_ref().map(|f| f.as_encoded_bytes()) {
        // For what opens programs without a terminal.
        Some(b"--run") if !configure => std::process::exit(prepare::run(args.collect())),
        Some(b"-V" | b"--version") => return println!("{name} {}", option_env!("SPW_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))),
        Some(b"-h" | b"--help") => { apps::use_language(); return print!("{}", help(configure)) }
        Some(b"--") => file = args.next(),
        Some(f) if f.starts_with(b"-") => {
            apps::use_language();
            let f = String::from_utf8_lossy(f);
            eprintln!("{name}: {}{f}\n{}", t("没有这个选项：", "no such option: "), t("用 --help 查看用法。", "See --help."));
            std::process::exit(2)
        }
        _ => {}
    }
    let token = std::env::var("XDG_ACTIVATION_TOKEN").ok().filter(|t| !t.is_empty());
    // It's for us, and not for what's started from here.
    // SAFETY: nothing else is running yet.
    unsafe { std::env::remove_var("XDG_ACTIVATION_TOKEN"); }
    apps::use_language();
    let theme = qingqi::theme::load();
    let family = theme.font.clone();
    let opened = std::cell::Cell::new(false);
    let r = if configure {
        let Some(f) = file else { eprintln!("shorin-proton-wrapper-configure: {}", t("未提供可执行文件", "no executable provided")); std::process::exit(1) };
        let exe = paths::real(&f.to_str().filter(|f| f.starts_with("file:")).and_then(qingqi::from_uri).unwrap_or_else(|| paths::expand(Path::new(&f))));
        let (tell, got) = mpsc::channel();
        std::thread::spawn(move || tell.send(qingqi::screens::screens()).ok());
        // It's as high as what's in it, which is only known inside.
        let size = (configure::WIDE as i32, 280);
        run("io.github.shorin.proton_wrapper_configure", t("运行 Windows 程序", "Run Windows Software"), None, size, size, &family, |w| {
            opened.set(true);
            if token.is_some() { w.activate(token.as_deref()); }
            let s = configure::Configure::new(&exe, w.waker(), got.recv_timeout(Duration::from_millis(50)).unwrap_or_default());
            let (x, y) = s.size();
            w.resize(x, y);
            Host { ui: Ui::new(theme, w.waker()), s }
        })
    } else {
        let single::First::Us(bus) = single::first(manager::NAME, token.as_deref()) else { return };
        let last = manager::Last::default();
        let r = run(manager::NAME, manager::title(), None, (1000, 700), (560, 380), &family, |w| {
            opened.set(true);
            if token.is_some() { w.activate(token.as_deref()); }
            Host { s: manager::Manager::new(&theme, w.waker(), last.clone(), bus), ui: Ui::new(theme, w.waker()) }
        });
        last.wait();
        r
    };
    if let Err(e) = r {
        eprintln!("{own}: {}: {e}", if opened.get() { t("窗口已中断", "lost the window") } else { t("无法打开窗口，需要 Wayland", "can't open a window, Wayland is needed") });
        std::process::exit(1);
    }
}
