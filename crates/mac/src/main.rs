mod app;
mod canvas;
mod command;
mod decode;
mod develop;
mod files;
mod gpu;
mod loader;
mod marks;
mod media;
mod memory;
mod menu;
mod player;
mod preview;
mod retouch;
mod save;
#[cfg(feature = "selftest")]
mod selftest;

mod thumbcache;
mod thumbs;
mod ui;
mod vector;

fn main() {
    // Which FFmpeg it found and under which license, for scripts/bundle.sh.
    if std::env::args().nth(1).as_deref() == Some("--ffmpeg") {
        let (version, license) = media::ffmpeg();
        return println!("FFmpeg {version}, {license}");
    }
    app::run();
}
