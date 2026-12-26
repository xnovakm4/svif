mod app;
mod canvas;
mod command;
mod decode;
mod develop;
mod files;
mod gpu;
mod loader;
mod marks;
mod memory;
mod menu;
mod retouch;
mod save;
#[cfg(feature = "selftest")]
mod selftest;

mod thumbcache;
mod thumbs;
mod ui;
mod vector;

fn main() {
    app::run();
}
