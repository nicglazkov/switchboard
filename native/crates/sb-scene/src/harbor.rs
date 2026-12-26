//! The live harbor: every computer is a lighthouse and every chat is a ship.
//!
//! How near a ship is says how much it needs you. Far out and under way, it works. In front with a round light up its
//! mast, it needs you. At its computer's jetty with its lights on, it waits for your next message; tied up dark, it's
//! finished. A computer that's off is dark, and its working ships lie still far out.
//!
//! A chat that belongs to another one is a small boat on a line behind that one's ship, wherever it runs. When it needs
//! you, it has a light up its own mast and the ship brings it in to the front.
//!
//! The app says what's true (`Harbor`), where there's room (`View`) and what the hand does (`Hand`). A thread of its own
//! draws, and hands back pictures. Each one carries a `Map` that says what's under a point and where names go, so
//! a click always hits what the picture on the screen shows.
//!
//! This part has no graphics in it and can be used without the `gpu` feature.

/// What a computer looks like. When the app doesn't know, it says `Desktop`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Kind {
    /// The one that runs Switchboard's server: a tall, striped lighthouse with a keeper's house.
    Home,
    #[default]
    Desktop,
    Laptop,
    Server,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Computer {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub online: bool,
}

/// Whose chat it is: the pennant at the top of its mast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Agent {
    Claude,
    Codex,
    #[default]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Doing {
    Working,
    /// It has a question or wants permission.
    NeedsYou,
    /// It answered and waits for the next message.
    #[default]
    Idle,
    Finished,
    /// It can't go on by itself: it stalled, or nobody knows. Far out and dark. The scene shows every ship of a computer
    /// that's off like this, unless it's finished, and there they lie still.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chat {
    /// Stays the same for as long as the chat is there. A chat with a new id is a new ship.
    pub id: String,
    pub title: String,
    pub agent: Agent,
    /// The `Computer::id` it runs on. A chat on a computer that isn't in the list isn't drawn.
    pub computer: String,
    pub doing: Doing,
    /// The chat it belongs to: it's a boat behind that one's ship. There's room for `BOATS`, the first ones in the list.
    /// If that chat isn't there, or is a boat itself, this one isn't drawn.
    pub under: Option<String>,
    /// Its name always shows: a boat that says how many sub-chats it stands for. The other boats never do that, also
    /// not when they need you. A ship does when it needs you.
    pub named: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Season {
    #[default]
    Summer,
    Autumn,
    Winter,
    Spring,
}

/// Something in the harbor that can be pointed at.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum What {
    Chat(String),
    Computer(String),
}

/// Everything the picture is about.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Harbor {
    /// From left to right.
    pub computers: Vec<Computer>,
    /// In the order they last changed, the oldest first. The home light points at the first one that needs you.
    pub chats: Vec<Chat>,
    /// 0 is midday, 1 is dusk.
    pub hour: f32,
    pub season: Season,
    /// What the pointer or the keyboard is on. It stands out a little.
    pub hot: Option<What>,
}

/// How many boats a ship can have.
pub const BOATS: usize = 3;

/// How many ships of one computer there's room for: under way, in front and at the jetty.
pub(crate) const ROOM: [usize; 3] = crate::traffic::COUNTS;

impl Harbor {
    /// It needs you, as far as anybody knows: its computer isn't off.
    pub(crate) fn needs(&self, c: &Chat) -> bool {
        c.doing == Doing::NeedsYou && self.computers.iter().all(|x| x.id != c.computer || x.online)
    }

    /// The boats behind a chat's ship.
    pub(crate) fn boats<'a>(&'a self, chat: &'a str) -> impl Iterator<Item = &'a Chat> {
        self.chats.iter().filter(move |c| c.under.as_deref() == Some(chat)).take(BOATS)
    }

    /// How many chats of a computer have no room in the harbor and stay out of sight.
    pub fn away(&self, computer: &str) -> usize {
        let online = self.computers.iter().any(|c| c.id == computer && c.online);
        let mut n = [0usize; 3];
        for c in self.chats.iter().filter(|c| c.computer == computer && c.under.is_none()) {
            n[match c.doing {
                _ if online && self.boats(&c.id).any(|b| self.needs(b)) => 1,
                Doing::Finished => 2,
                _ if !online => 0,
                Doing::Idle => 2,
                Doing::NeedsYou => 1,
                Doing::Working | Doing::Stopped => 0,
            }] += 1;
        }
        // One that needs you and finds no room in front stays under way.
        (n[0] + n[1].saturating_sub(ROOM[1])).saturating_sub(ROOM[0]) + n[2].saturating_sub(ROOM[2])
    }
}

/// What the hand does to the camera. Distances are in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hand {
    /// Takes hold: a camera that's still gliding stops.
    Hold,
    /// Goes around the harbor.
    Turn([f32; 2]),
    /// Moves it sideways: right button, Shift, or two fingers.
    Pan([f32; 2]),
    /// Lets go. The camera glides on for a moment.
    LetGo,
    /// 1 is no change, 2 is twice as near. `at` stays where it is in the picture (logical pixels from its top left).
    Zoom { by: f32, at: [f32; 2] },
    /// Back to where it started: a double click, or a key.
    Reset,
}

/// How far a pressed pointer may move and still be a click, in logical pixels.
pub const CLICK: f32 = 5.;

/// A pointer that is held down over the picture. It tells a click from a drag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Press {
    from: [f32; 2],
    last: [f32; 2],
    pan: bool,
    drag: bool,
}

impl Press {
    /// `pan` for the right button or with Shift.
    pub fn new(at: [f32; 2], pan: bool) -> Press {
        Press { from: at, last: at, pan, drag: false }
    }

    /// What to tell the stage, once it has moved far enough to be a drag.
    pub fn moved(&mut self, at: [f32; 2]) -> Option<Hand> {
        let [dx, dy] = [at[0] - self.from[0], at[1] - self.from[1]];
        self.drag |= dx.hypot(dy) > CLICK;
        if !self.drag {
            return None;
        }
        let by = [at[0] - self.last[0], at[1] - self.last[1]];
        self.last = at;
        Some(if self.pan { Hand::Pan(by) } else { Hand::Turn(by) })
    }

    /// True if it was a drag. Then tell the stage `LetGo`; if not, it was a click, on whatever is under the point.
    pub fn dragged(&self) -> bool {
        self.drag
    }
}

/// Where one thing is in a picture. Places and sizes are parts of the picture, 0 to 1 from the top left.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub what: What,
    /// The middle of the shape that can be clicked, and half its width and height.
    pub at: [f32; 2],
    pub half: [f32; 2],
    /// The middle of the lower edge of its name: above a lighthouse, above a ship's mast.
    pub name: [f32; 2],
    /// How far from the eye. Smaller is in front.
    pub far: f32,
    /// Its name always shows: computers, ships that need you, and `Chat::named`. The others show theirs when they're
    /// `hot`, and when the app likes.
    pub named: bool,
}

/// Everything that can be pointed at in one picture, the nearest first.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Map {
    pub marks: Vec<Mark>,
}

/// A name with a place of its own, in logical pixels from the top left of the picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    pub what: What,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The least size of something to click, in logical pixels.
const FINGER: f32 = 24.;
/// Between two names, and between a name and the edge.
const GAP: f32 = 4.;

impl Map {
    pub fn new(mut marks: Vec<Mark>) -> Map {
        marks.sort_by(|a, b| a.far.total_cmp(&b.far));
        Map { marks }
    }

    pub fn find(&self, what: &What) -> Option<&Mark> {
        self.marks.iter().find(|m| m.what == *what)
    }

    /// What's under a point of a picture that is `size` big, all in logical pixels. Small ones are a little
    /// easier to hit than they look.
    pub fn under(&self, at: [f32; 2], size: [f32; 2]) -> Option<&What> {
        let off = |m: &Mark| {
            let side = |i: usize| {
                let half = (m.half[i] * size[i]).max(FINGER / 2.);
                (at[i] - m.at[i] * size[i]) / half
            };
            side(0).hypot(side(1))
        };
        let exact = |m: &&Mark| (0..2).all(|i| (at[i] - m.at[i] * size[i]).abs() <= m.half[i] * size[i]);
        // First whatever is really there, the nearest one. Then the closest of those that are too small to hit.
        // The upper half of a ship is mostly air around its mast: a smaller thing behind that is what's meant.
        let hit = self.marks.iter().find(exact).and_then(|m| {
            let air = matches!(m.what, What::Chat(_)) && at[1] < m.at[1] * size[1];
            let small = |a: &&Mark, b: &&Mark| (a.half[0] * a.half[1]).total_cmp(&(b.half[0] * b.half[1]));
            if air { self.marks.iter().filter(exact).min_by(small) } else { Some(m) }
        });
        let close = || {
            let near = self.marks.iter().map(|m| (m, off(m))).filter(|(_, d)| *d <= 1.);
            near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(m, _)| m)
        };
        hit.or_else(close).map(|m| &m.what)
    }

    /// Places for the names, so that none covers another. `wide` gives the size of a name; None leaves it out.
    /// `hot` is always there. After it come the ones that are `named`, the computers and the others, the nearest first; a
    /// name with no room is left out. No name lies over a lighthouse while there's room beside or below it.
    pub fn tags(&self, size: [f32; 2], hot: Option<&What>, wide: impl Fn(&Mark) -> Option<[f32; 2]>) -> Vec<Tag> {
        let rank = |m: &Mark| match m.what {
            _ if Some(&m.what) == hot => 0,
            What::Chat(_) if m.named => 1,
            What::Computer(_) => 2,
            What::Chat(_) => 3,
        };
        // Each lighthouse: left, top, right, bottom.
        let tower = |m: &&Mark| matches!(m.what, What::Computer(_));
        let edge = |m: &Mark, i: usize, by: f32| (m.at[i] + m.half[i] * by) * size[i];
        let towers: Vec<[f32; 4]> = self
            .marks
            .iter()
            .filter(tower)
            .map(|m| [edge(m, 0, -1.), edge(m, 1, -1.), edge(m, 0, 1.), edge(m, 1, 1.)])
            .collect();
        let mut marks: Vec<&Mark> = self.marks.iter().collect();
        marks.sort_by_key(|m| rank(m));
        let mut out: Vec<Tag> = vec![];
        for m in marks {
            let [x, y] = [m.name[0] * size[0], m.name[1] * size[1]];
            let seen = (0. ..=size[0]).contains(&x) && (0. ..=size[1]).contains(&(m.at[1] * size[1]));
            let Some([w, h]) = wide(m).filter(|_| seen) else { continue };
            let left = (x - w / 2.).min(size[0] - w - GAP).max(GAP);
            // At its own place, or else a little higher or lower.
            let free = [0., -1., 1., -2., 2., -3.].map(|k| Tag {
                what: m.what.clone(),
                x: left,
                y: (y - h + k * (h + GAP)).min(size[1] - h - GAP).max(GAP),
                w,
                h,
            });
            let clear = |t: &Tag| {
                out.iter()
                    .all(|o| t.x >= o.x + o.w + GAP || o.x >= t.x + t.w + GAP || t.y >= o.y + o.h || o.y >= t.y + t.h)
            };
            let over =
                |t: &Tag, [l, up, r, low]: &[f32; 4]| t.x < *r && t.x + t.w > *l && t.y < *low && t.y + t.h > *up;
            let open = |t: &Tag| !towers.iter().any(|b| over(t, b));
            // Beside or below a lighthouse it would cover, too, or beside another name. The nearest place wins.
            let mut all = free.to_vec();
            let names = out.iter().map(|o| [o.x, o.y, o.x + o.w, o.y + o.h]);
            for [l, up, r, low] in towers.iter().copied().chain(names) {
                for t in free.iter().filter(|t| over(t, &[l, up, r, low])) {
                    all.push(Tag { x: (l - GAP - w).floor(), ..t.clone() });
                    all.push(Tag { x: r + GAP, ..t.clone() });
                    all.push(Tag { y: low + GAP, ..t.clone() });
                }
            }
            all.retain(|t| t.x >= GAP && t.x + w + GAP <= size[0] && t.y + h + GAP <= size[1] && open(t) && clear(t));
            let far = |t: &Tag| (t.x - free[0].x).hypot(t.y - free[0].y);
            let near = all.into_iter().min_by(|a, b| far(a).total_cmp(&far(b)));
            if let Some(t) = near.or_else(|| free.iter().find(|t| clear(t)).cloned()) {
                out.push(t);
            }
        }
        out
    }
}

/// A finished picture: blue, green, red, alpha, row by row.
#[cfg(feature = "gpu")]
#[derive(Clone, PartialEq)]
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
    pub map: Map,
}

/// The thread that draws the harbor. Dropping it stops it and gives everything back; `wait_closed` waits for it like
/// for setup's.
#[cfg(feature = "gpu")]
pub struct Stage(crate::stage::Stage<crate::live::Live>);

#[cfg(feature = "gpu")]
impl Stage {
    /// Starts it. `tell` is called on the drawing thread, so it should only wake the app up. After `News::Still` there
    /// are no more pictures: show the list instead.
    pub fn open(tell: impl Fn(crate::News) + Send + 'static) -> Stage {
        Stage(crate::stage::Stage::start(tell))
    }

    /// What's true now. Call it with every change; the same again costs nothing.
    pub fn set(&self, h: Harbor) {
        self.0.set(h);
    }

    pub fn view(&self, v: crate::View) {
        self.0.view(v);
    }

    pub fn hand(&self, h: Hand) {
        self.0.hand(h);
    }

    /// Someone moved the pointer or pressed a key. After two minutes without this (or a `hand`) the ships come to rest
    /// and nothing is drawn until something happens.
    pub fn awake(&self) {
        self.0.awake();
    }

    /// Whether anyone can see it: false while the window is hidden or the list shows. Nothing is drawn then.
    pub fn seen(&self, on: bool) {
        self.0.seen(on);
    }

    /// Less motion, or a battery saver: every change is one new picture and nothing moves in between.
    pub fn calm(&self, on: bool) {
        self.0.calm(on);
    }

    /// The newest picture, once.
    pub fn take(&self) -> Option<Picture> {
        self.0.take().map(|f| Picture { w: f.w, h: f.h, bgra: f.bgra, map: f.map })
    }

    /// How many pictures were drawn, and how many were due but came too late.
    pub fn count(&self) -> (u64, u64) {
        self.0.count()
    }

    /// Stops and waits until everything has been given back. For tests and measuring: the app just drops it.
    pub fn close(self) -> bool {
        self.0.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(id: &str, at: [f32; 2], half: f32, far: f32) -> Mark {
        let name = [at[0], at[1] - half];
        Mark { what: What::Chat(id.into()), at, half: [half; 2], name, far, named: true }
    }

    const SIZE: [f32; 2] = [1000., 500.];

    #[test]
    fn a_click_hits_the_nearest_thing_and_small_ones_are_easier_to_hit() {
        let m = Map::new(vec![mark("behind", [0.5, 0.5], 0.2, 9.), mark("front", [0.5, 0.5], 0.05, 5.)]);
        let id = |at| m.under(at, SIZE).cloned();
        assert_eq!(id([500., 250.]), Some(What::Chat("front".into())));
        assert_eq!(id([600., 250.]), Some(What::Chat("behind".into())));
        assert_eq!(id([900., 250.]), None);
        // Seen past a ship's mast it's the small one behind, and on the hull it's the ship.
        let m = Map::new(vec![mark("ship", [0.5, 0.5], 0.2, 5.), mark("boat", [0.5, 0.5], 0.05, 9.)]);
        let id = |at| m.under(at, SIZE).cloned();
        assert_eq!(id([500., 240.]), Some(What::Chat("boat".into())));
        assert_eq!(id([500., 260.]), Some(What::Chat("ship".into())));
        let tiny = Map::new(vec![mark("tiny", [0.5, 0.5], 0.001, 9.)]);
        assert!(tiny.under([508., 250.], SIZE).is_some() && tiny.under([520., 250.], SIZE).is_none());
    }

    #[test]
    fn names_never_cover_each_other_and_the_hot_one_is_always_there() {
        let marks = (0..40).map(|i| mark(&i.to_string(), [0.45 + i as f32 * 0.002, 0.5], 0.02, i as f32)).collect();
        let hot = What::Chat("39".into());
        let tags = Map::new(marks).tags(SIZE, Some(&hot), |_| Some([120., 20.]));
        assert!(tags.len() > 1 && tags[0].what == hot);
        for (i, a) in tags.iter().enumerate() {
            assert!(a.x >= 0. && a.x + a.w <= SIZE[0] && a.y >= 0. && a.y + a.h <= SIZE[1]);
            for b in &tags[i + 1..] {
                assert!(a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn a_name_with_no_room_above_or_below_goes_beside_the_others() {
        // Nine at one place, and only six rows to put them in.
        let marks = (0..9).map(|i| mark(&i.to_string(), [0.5, 0.5], 0.02, i as f32)).collect();
        assert_eq!(Map::new(marks).tags(SIZE, None, |_| Some([120., 20.])).len(), 9);
    }

    #[test]
    fn a_name_lies_beside_a_lighthouse_and_not_over_it() {
        // It's 40 wide and 200 high, and what's named is behind its middle.
        let tower = |half: [f32; 2]| Mark {
            what: What::Computer("t".into()),
            half,
            name: [0.5, 0.5 - half[1]],
            ..mark("", [0.5, 0.5], 0., 5.)
        };
        let tags =
            |half| Map::new(vec![tower(half), mark("a", [0.5, 0.5], 0.02, 9.)]).tags(SIZE, None, |_| Some([120., 20.]));
        let find = |half| tags(half).into_iter().find(|t| t.what == What::Chat("a".into())).unwrap();
        let t = find([0.02, 0.2]);
        assert!(t.x + t.w <= 480. || t.x >= 520., "{t:?}");
        assert!((t.y - 240.).abs() < 40., "still at its own height: {t:?}");
        // No room anywhere else: better there than nowhere.
        assert_eq!(find([0.5, 0.5]).x, 440.);
    }

    #[test]
    fn the_chats_with_no_room_are_counted() {
        let chat = |i: usize, doing| Chat {
            id: i.to_string(),
            title: String::new(),
            agent: Agent::Claude,
            computer: "a".into(),
            doing,
            under: None,
            named: false,
        };
        let away = |online, [work, need, idle]: [usize; 3]| {
            let all = [(work, Doing::Working), (need, Doing::NeedsYou), (idle, Doing::Idle)];
            let chats = all.into_iter().flat_map(|(n, d)| (0..n).map(move |i| chat(i, d))).collect();
            let a = Computer { id: "a".into(), name: "Studio".into(), kind: Kind::Home, online };
            Harbor { computers: vec![a], chats, ..Default::default() }.away("a")
        };
        assert_eq!(away(true, [7, 3, 3]), 0);
        assert_eq!(away(true, [8, 3, 3]), 1);
        assert_eq!(away(true, [7, 4, 3]), 1);
        assert_eq!(away(true, [2, 5, 7]), 4);
        // Off, they all lie where the working ones are.
        assert_eq!(away(false, [2, 5, 7]), 7);
    }

    #[test]
    fn a_small_move_is_a_click_and_a_bigger_one_a_drag() {
        let mut p = Press::new([10., 10.], false);
        assert_eq!(p.moved([12., 11.]), None);
        assert!(!p.dragged());
        assert_eq!(p.moved([20., 11.]), Some(Hand::Turn([10., 1.])));
        // Back to where it was pressed: it stays a drag.
        assert_eq!(p.moved([10., 10.]), Some(Hand::Turn([-10., -1.])));
        assert!(p.dragged());
        assert_eq!(Press::new([0.; 2], true).moved([9., 0.]), Some(Hand::Pan([9., 0.])));
    }
}
