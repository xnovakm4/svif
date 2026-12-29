//! Everything the user can ask for. Menus, buttons and keys all end here.

macro_rules! commands {
    ($($name:ident),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Command { $($name),* }
        impl Command {
            const ALL: &[Command] = &[$(Command::$name),*];
        }
    };
}

commands!(
    Prev,
    Next,
    First,
    Last,
    ZoomIn,
    ZoomOut,
    Full,
    Fit,
    Fill,
    Lock,
    RotateLeft,
    RotateRight,
    Trash,
    Undo,
    Redo,
    History,
    FlipAcross,
    FlipDown,
    Adjust,
    AdjustReset,
    Auto,
    ToneColor,
    ToneMono,
    ToneSepia,
    Negative,
    CurveAll,
    CurveRed,
    CurveGreen,
    CurveBlue,
    CopyImage,
    Print,
    OpenWith,
    Slideshow,
    Copy,
    Reveal,
    Open,
    Leave,
    Window,
    PhotoText,
    Grid,
    Crop,
    CropFree,
    Crop11,
    Crop43,
    Crop34,
    Crop32,
    Crop23,
    Crop169,
    Crop916,
    CropSizes,
    CropSwap,
    CropApply,
    CropCancel,
    Resize,
    Canvas,
    Retouch,
    Draw,
    ToolSelect,
    ToolHeal,
    ToolClone,
    ToolRedEye,
    ToolPen,
    ToolLine,
    ToolArrow,
    ToolBox,
    ToolOval,
    ToolText,
    Ink0,
    Ink1,
    Ink2,
    Ink3,
    Ink4,
    Ink5,
    Ink6,
    Ink7,
    Filled,
    StudioDone,
    Save,
    SaveAll,
    Revert,
    Play,
    Mute,
    PinTop,
    PinLeft,
    PinRight,
    PinBottom,
    AllPanels,
    Help,
    Allow,
    WheelBrowses,
    WheelZooms,
    DeviceAuto,
    DeviceMouse,
    DeviceTrackpad,
    Memory2,
    Memory4,
    Memory8,
    Blur,
    SettingsFile,
    Install,
    Update,
    AutoUpdate,
    RememberEdits,
    KeepThumbs,
    StartLast,
    StartPictures,
    StartFolder,
    StartNothing,
    UseEdits,
    FileTypes,
    SortName,
    SortDate,
    SortSize,
    SortType,
    SortReverse,
    ShowAll,
    ShowPictures,
    ShowRaw,
    ShowDrawings,
    ShowVideos,
    Find,
    Parent,
    FitWidth,
    FitHeight,
    AutoPlay,
    ShowSounds,
    SoundContinue,
    ShowSupported,
    Subtitles,
    NextSubtitles,
    NextSound,
    ChooseSubtitles,
    ChooseSound,
    Resume,
);

impl Command {
    /// Zero is the default tag of everything, so tags start at one.
    pub fn tag(self) -> isize {
        self as isize + 1
    }
    pub fn from_tag(t: isize) -> Option<Command> {
        Self::ALL.get(usize::try_from(t - 1).ok()?).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tags_round_trip() {
        for c in Command::ALL {
            assert_eq!(Command::from_tag(c.tag()), Some(*c));
        }
        assert_eq!((Command::from_tag(0), Command::from_tag(999)), (None, None));
    }
}
