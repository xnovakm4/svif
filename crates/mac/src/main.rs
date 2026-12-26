mod app;
mod canvas;
mod command;
mod decode;
mod develop;
mod files;
mod gpu;
mod loader;
mod menu;
mod save;
#[cfg(feature = "selftest")]
mod selftest;
mod thumbs;
mod ui;
mod vector;

fn main() {
    app::run();
}
