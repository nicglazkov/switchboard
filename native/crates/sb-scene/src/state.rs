//! What the picture shows. The app fills this in from what it really knows, and the scene moves to match.

/// Where setup is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Step {
    /// The installer.
    Install,
    #[default]
    Open,
    /// Making this computer the home computer, or joining the one that is.
    Home,
    /// The optional settings, one stretch of the pier for each page.
    Options(u8),
    /// Signing in to Claude and Codex.
    Account,
    Phone,
    /// Adding another computer.
    Computers,
    Chat,
    Done,
}

/// How a computer is doing.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Link {
    /// Not there, or not reached yet.
    #[default]
    Off,
    /// Being set up or added: how far it really is, 0 to 1.
    Working(f32),
    /// Nothing has happened for a while. The picture holds still where it was.
    Stalled(f32),
    Failed,
    On,
}

impl Link {
    /// How far it is, 0 to 1. A number that makes no sense is no progress.
    pub fn part(self) -> f32 {
        match self {
            Link::Working(p) | Link::Stalled(p) if p.is_finite() => p.clamp(0., 1.),
            Link::On => 1.,
            _ => 0.,
        }
    }
}

/// An account with Claude or Codex: one cottage each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Account {
    #[default]
    Off,
    /// Signing in, in the other tool's own window.
    Waiting,
    On,
}

/// The sign on a flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sign {
    Talk,
    Tag,
    Signpost,
    Moon,
    Team,
    Compass,
    Stack,
    Rings,
    Bell,
    Door,
}

impl Sign {
    pub const ALL: [Sign; 10] = [
        Sign::Talk,
        Sign::Tag,
        Sign::Signpost,
        Sign::Moon,
        Sign::Team,
        Sign::Compass,
        Sign::Stack,
        Sign::Rings,
        Sign::Bell,
        Sign::Door,
    ];
}

/// One optional setting: its sign, the page it's on, and if it's on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flag {
    pub sign: Sign,
    pub page: u8,
    pub on: bool,
}

/// Everything the picture is about. Names of computers aren't in here: the app writes them itself, at a frame's `spots`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Setup {
    pub step: Step,
    /// How much the installer has copied, 0 to 1. Only for `Step::Install`.
    pub copied: f32,
    /// This computer. Its lamp is lit from `Working(0.)` on, and a window for each quarter.
    pub here: Link,
    /// The home computer, when it's another one.
    pub host: Link,
    /// How many characters of its code have been typed, while the app asks for it.
    pub code: Option<u8>,
    /// The computer being added.
    pub added: Link,
    pub flags: Vec<Flag>,
    pub claude: Account,
    pub codex: Account,
    pub phone: bool,
    /// The first chat runs.
    pub chat: bool,
}

/// Something in the picture that the app may write a name under (or beside, for the chat).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Here,
    Host,
    Added,
    Claude,
    Codex,
    Phone,
    Chat,
}

impl Spot {
    pub const ALL: [Spot; 7] =
        [Spot::Here, Spot::Host, Spot::Added, Spot::Claude, Spot::Codex, Spot::Phone, Spot::Chat];
}

/// Where the picture goes, in logical pixels. The picture fills the window; `free` is the part that nothing covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    /// x, y, width, height
    pub free: [f32; 4],
}

impl View {
    pub fn full(w: f32, h: f32, scale: f32) -> View {
        View { w, h, scale, free: [0., 0., w, h] }
    }

    /// Too narrow for the wide compositions.
    pub fn small(&self) -> bool {
        self.w < 760.
    }

    pub fn ok(&self) -> bool {
        let all = [self.w, self.h, self.scale].into_iter().chain(self.free);
        // Wider than any screen is a mistake somewhere.
        let real = all.into_iter().all(|v| v.is_finite() && v.abs() < 1e5);
        real && self.w >= 2. && self.h >= 2. && self.free[2] >= 1. && self.free[3] >= 1. && self.scale > 0.
    }
}
