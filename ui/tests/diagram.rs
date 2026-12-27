use egui::accesskit::Role;
use egui::emath::TSTransform;
use egui::{
    Context, Event, Id, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect,
    TouchPhase, UiBuilder, Vec2,
};
use ui::diagram::{
    DiagramAct, DiagramAdd, DiagramDot, DiagramDotOf, DiagramDotPlace, DiagramDotShows, DiagramEnd,
    DiagramEntry, DiagramFrame, DiagramJoin, DiagramLayout, DiagramNode, DiagramNodeLook,
    DiagramPart, DiagramPicked, DiagramPlaying, DiagramShown, DiagramTaker, DiagramView,
    DiagramWire, NodeDiagram, WAY_BACK, WAY_OF_VALUE, WAY_ON,
};
use ui::input::InputField;

type Act = DiagramAct<&'static str, &'static str>;
type Dot = DiagramDotOf<&'static str, &'static str>;
type Picked = DiagramPicked<&'static str, &'static str>;
type Wire = DiagramWire<&'static str, &'static str>;
type Join = DiagramJoin<&'static str, &'static str>;

const SCREEN: Vec2 = Vec2::new(1200.0, 800.0);
const WIDE: f32 = 160.0;
const FIND: &str = "Find a step";

/// A step of a made-up routine: with `ways` it has a dot on each row of its body, and else one at
/// its head, beside one for when it fails that shows only when it matters.
#[derive(Clone)]
struct Step {
    key: &'static str,
    at: Pos2,
    look: DiagramNodeLook,
    words: &'static str,
    ways: &'static [&'static str],
    /// The values it hands on, and those it reads.
    gives: &'static [&'static str],
    reads: &'static [&'static str],
    typed: String,
}

/// A page with a diagram on it, whose owner does to it what the diagram tells was done.
struct Page {
    ctx: Context,
    time: f64,
    frame: DiagramFrame,
    steps: Vec<Step>,
    wires: Vec<Wire>,
    picked: Picked,
    adding: Option<DiagramAdd<&'static str, &'static str>>,
    playing: Option<DiagramPlaying<&'static str, &'static str>>,
    /// The entry that is being renamed, and what is typed for its name.
    renaming: Option<(&'static str, &'static str)>,
    renamed: String,
    /// The one step that takes no value.
    refuses: &'static str,
    view: DiagramView<&'static str, &'static str>,
    /// What a screen reader is told of each widget, and where it is.
    said: Vec<(String, Role, Rect)>,
    scrolled: Vec2,
    /// How the page itself stands on screen.
    lifted: TSTransform,
}

type Shown = DiagramShown<&'static str, &'static str>;

impl Page {
    fn new(steps: &[(&'static str, f32, f32)], wires: &[(&'static str, &'static str)]) -> Page {
        let ctx = Context::default();
        ui::apply(&ctx);
        ctx.enable_accesskit();
        // What a test measures must not still be sliding into place.
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let steps = steps.iter().map(|(key, x, y)| Step {
            key,
            at: Pos2::new(*x, *y),
            look: DiagramNodeLook::Step,
            words: "",
            ways: &[],
            gives: &[],
            reads: &[],
            typed: String::new(),
        });
        let mut page = Page {
            ctx,
            time: 0.0,
            frame: DiagramFrame::Whole,
            steps: steps.collect(),
            wires: wires.iter().map(|(from, to)| wire(from, to)).collect(),
            picked: Picked::default(),
            adding: None,
            playing: None,
            renaming: None,
            renamed: String::new(),
            refuses: "",
            view: DiagramView::default(),
            said: Vec::new(),
            scrolled: Vec2::ZERO,
            lifted: TSTransform::IDENTITY,
        };
        page.rest();
        page
    }

    /// The step `key` as where things start.
    fn starting(mut self, key: &str) -> Page {
        self.step(key).look = DiagramNodeLook::Start;
        self
    }

    fn with_ways(mut self, key: &str, ways: &'static [&'static str]) -> Page {
        self.step(key).ways = ways;
        self.rest();
        self
    }

    /// `from` hands on `values`, each to an entry of the same name in every one of `to`.
    fn handing(mut self, from: &'static str, values: Values, to: &[&'static str]) -> Page {
        self.step(from).gives = values;
        for reader in to {
            self.step(reader).reads = values;
            for value in values {
                self.join(value_join(from, value, reader));
            }
        }
        self.rest();
        self
    }

    fn step(&mut self, key: &str) -> &mut Step {
        let step = self.steps.iter_mut().find(|step| step.key == key);
        step.unwrap_or_else(|| panic!("no step {key}"))
    }

    /// One frame of `events` with `modifiers` held.
    fn frame(&mut self, events: Vec<Event>, modifiers: Modifiers) -> Shown {
        self.time += 0.05;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)),
            time: Some(self.time),
            events: [Event::ModifiersChanged(modifiers)]
                .into_iter()
                .chain(events)
                .collect(),
            ..RawInput::default()
        };
        let mut steps = self.steps.clone();
        let renaming = self.renaming;
        let nodes: Vec<DiagramNode<&str, &str>> =
            (self.steps.iter().map(|step| node(step, renaming))).collect();
        let refuses = self.refuses;
        let takes = |_: &Dot, taker: &DiagramTaker<&str, &str>| {
            let (DiagramTaker::Entry(node, _) | DiagramTaker::Place(node, _)) = taker;
            **node != refuses
        };
        let mut done_naming = false;
        let mut acts = Vec::new();
        let mut shown = None;
        let mut output = self.ctx.clone().run_ui(input, |ui| {
            ui.ctx().set_transform_layer(ui.layer_id(), self.lifted);
            let page = ui.max_rect().shrink(20.0);
            self.scrolled += ui.input(|input| input.smooth_scroll_delta());
            let mut ui = ui.new_child(UiBuilder::new().max_rect(page));
            let diagram = NodeDiagram {
                id: Id::new("diagram"),
                frame: self.frame,
                nodes: &nodes,
                wires: &self.wires,
                picked: &self.picked,
                adding: self.adding.as_ref(),
                takes: &takes,
                playing: self.playing.as_ref(),
                find_hint: FIND,
            };
            let mut drawn = diagram.show(&mut ui, &mut self.view, |ui, part| match part {
                DiagramPart::Body(key, rows) => {
                    let step = steps.iter_mut().find(|step| step.key == *key);
                    let step = step.expect("a step that is there");
                    for way in step.ways {
                        let field = InputField::new(&mut step.typed);
                        let field = field.show(ui).rect;
                        rows.beside(way, field);
                        rows.place(way, field);
                    }
                }
                DiagramPart::Name(..) => {
                    let field = InputField::new(&mut self.renamed).show(ui);
                    done_naming |= field.lost_focus();
                }
                DiagramPart::Head(_) | DiagramPart::Tools => {}
            });
            acts.append(&mut drawn.acts);
            shown = Some(drawn);
        });
        if done_naming {
            self.renaming = None;
        }
        output.textures_delta.clear();
        if let Some(update) = output.platform_output.accesskit_update {
            let said = update.nodes.into_iter().filter_map(|(_, node)| {
                let bounds = node.bounds()?;
                let label = node.label().or_else(|| node.value())?.to_owned();
                let at = Rect::from_min_max(
                    Pos2::new(bounds.x0 as f32, bounds.y0 as f32),
                    Pos2::new(bounds.x1 as f32, bounds.y1 as f32),
                );
                Some((label, node.role(), at))
            });
            self.said = said.collect();
        }
        self.steps = steps;
        let mut shown = shown.expect("the diagram drawn");
        shown.acts = acts;
        for act in &shown.acts {
            self.does(act.clone());
        }
        shown
    }

    fn does(&mut self, act: Act) {
        match act {
            DiagramAct::Pick(picked) => self.picked = picked,
            DiagramAct::Move(layout) | DiagramAct::Tidy(layout) => {
                for (key, at) in layout.nodes {
                    self.step(key).at = at;
                }
                for (wire, bends) in layout.bends {
                    self.bend(&wire, bends);
                }
            }
            DiagramAct::Join(join) => self.join(join),
            DiagramAct::Unjoin(join) => self.wires.retain(|wire| wire.join != join),
            DiagramAct::Bend { wire, bends } => self.bend(&wire, bends),
            DiagramAct::Hand { from, node, place } => {
                self.step(node).typed = format!("{} in {place}", from.dot);
            }
            DiagramAct::Rename { node, entry } => self.renaming = Some((node, entry)),
            DiagramAct::Add(add) => self.adding = Some(add),
            DiagramAct::Insert { node, at, joins } => {
                self.step(node).at = at;
                joins.into_iter().for_each(|join| self.join(join));
            }
            DiagramAct::Remove { nodes, joins } => {
                joins.into_iter().for_each(|join| self.join(join));
                self.steps.retain(|step| !nodes.contains(&step.key));
                self.wires.retain(|Wire { join, .. }| {
                    !nodes.contains(join.to.node()) && !nodes.contains(&join.from.node)
                });
            }
        }
    }

    fn join(&mut self, join: Join) {
        if let DiagramEnd::Node(_) = join.to {
            self.wires.retain(|wire| wire.join.from != join.from);
        }
        self.wires.push(Wire {
            join,
            bends: Vec::new(),
        });
    }

    fn bend(&mut self, join: &Join, bends: Vec<Pos2>) {
        let wire = self.wires.iter_mut().find(|wire| wire.join == *join);
        wire.expect("a wire that is there").bends = bends;
    }

    fn rest(&mut self) -> Shown {
        self.frame(Vec::new(), Modifiers::NONE);
        self.frame(Vec::new(), Modifiers::NONE)
    }

    fn node(&mut self, key: &str) -> Rect {
        let shown = self.rest();
        let node = shown.nodes.iter().find(|(node, _)| *node == key);
        node.unwrap_or_else(|| panic!("{key} is drawn")).1
    }

    /// The handle a node is dragged by, at the start of its head.
    fn grip(&mut self, key: &str) -> Pos2 {
        self.node(key).left_top() + Vec2::new(17.0, 18.0)
    }

    fn dot(&mut self, node: &'static str, dot: &'static str) -> Pos2 {
        let shown = self.rest();
        let mut dots = shown.dots.iter();
        let found = dots.find(|(of, _)| *of == DiagramDotOf { node, dot });
        found
            .unwrap_or_else(|| panic!("the dot {dot} of {node} shows"))
            .1
    }

    /// The points of the wire from `node` on screen.
    fn line(&mut self, node: &str) -> Vec<Pos2> {
        let shown = self.rest();
        let wire = shown
            .wires
            .into_iter()
            .find(|wire| wire.join.from.node == node);
        wire.unwrap_or_else(|| panic!("a wire leads from {node}"))
            .points
    }

    fn press(&mut self, at: Pos2, button: PointerButton, modifiers: Modifiers) -> Vec<Act> {
        // Long enough after what came before not to be taken for a double click.
        self.time += 1.0;
        self.frame(vec![Event::PointerMoved(at)], modifiers);
        let event = |pressed| Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers,
        };
        let mut acts = self.frame(vec![event(true)], modifiers).acts;
        acts.extend(self.frame(vec![event(false)], modifiers).acts);
        acts.extend(self.rest().acts);
        acts
    }

    fn click(&mut self, at: Pos2) -> Vec<Act> {
        self.press(at, PointerButton::Primary, Modifiers::NONE)
    }

    /// Presses the button a screen reader calls `name`.
    fn click_on(&mut self, name: &str) -> Vec<Act> {
        let at = self.widget(name).center();
        self.click(at)
    }

    fn widget(&mut self, name: &str) -> Rect {
        self.rest();
        let mut said = self.said.iter();
        let found = said.find(|(said, role, _)| said == name && *role != Role::Label);
        found
            .unwrap_or_else(|| panic!("{name} shows: {:?}", self.said))
            .2
    }

    fn hold(&mut self, from: Pos2, to: Pos2) {
        self.time += 1.0;
        self.frame(vec![Event::PointerMoved(from)], Modifiers::NONE);
        self.frame(vec![button(from, true)], Modifiers::NONE);
        for step in 1..=4 {
            let at = from + (to - from) * (step as f32 / 4.0);
            self.frame(vec![Event::PointerMoved(at)], Modifiers::NONE);
        }
    }

    fn let_go(&mut self, at: Pos2) -> Vec<Act> {
        self.frame(vec![button(at, false)], Modifiers::NONE).acts
    }

    /// What dragging from one point to another comes to as it is let go.
    fn drag(&mut self, from: Pos2, to: Pos2) -> Vec<Act> {
        self.hold(from, to);
        self.let_go(to)
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) -> Vec<Act> {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        let mut acts = self.frame(vec![event(true), event(false)], modifiers).acts;
        acts.extend(self.rest().acts);
        acts
    }

    fn plain(&mut self, key: Key) -> Vec<Act> {
        self.key(key, Modifiers::NONE)
    }

    fn types(&mut self, text: &str) -> Shown {
        self.frame(vec![Event::Text(text.to_owned())], Modifiers::NONE);
        self.rest()
    }

    fn wheel(&mut self, at: Pos2, up: f32, modifiers: Modifiers) {
        self.frame(vec![Event::PointerMoved(at)], modifiers);
        let turned = Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: Vec2::new(0.0, up),
            phase: TouchPhase::Move,
            modifiers,
        };
        self.frame(vec![turned], modifiers);
        for _ in 0..20 {
            self.frame(Vec::new(), modifiers);
        }
    }

    /// The readers of the values of `node`, in order.
    fn readers(&self, node: &str) -> Vec<&'static str> {
        let value = |wire: &&Wire| {
            wire.join.from.node == node && matches!(wire.join.to, DiagramEnd::Entry(..))
        };
        let values = self.wires.iter().filter(value);
        values.map(|wire| *wire.join.to.node()).collect()
    }

    /// What goes on to what, in order, without the values that are handed on.
    fn wiring(&self) -> Vec<(&'static str, &'static str)> {
        let leads_on = |wire: &&Wire| matches!(wire.join.to, DiagramEnd::Node(_));
        let mut wiring: Vec<_> = (self.wires.iter().filter(leads_on))
            .map(|wire| (wire.join.from.node, *wire.join.to.node()))
            .collect();
        wiring.sort_unstable();
        wiring
    }
}

type Values = &'static [&'static str];

fn node(
    step: &Step,
    renaming: Option<(&str, &str)>,
) -> DiagramNode<'static, &'static str, &'static str> {
    let mut dots: Vec<DiagramDot<&str>> = (step.ways.iter())
        .map(|way| DiagramDot {
            key: *way,
            name: way,
            place: DiagramDotPlace::Body,
            shows: DiagramDotShows::Always,
        })
        .collect();
    if dots.is_empty() {
        dots.push(DiagramDot {
            key: "then",
            name: "then",
            place: DiagramDotPlace::Head,
            shows: DiagramDotShows::Always,
        });
        dots.push(DiagramDot {
            key: "if unable",
            name: "if unable",
            place: DiagramDotPlace::Row,
            shows: DiagramDotShows::PickedOrWired,
        });
    }
    dots.extend(step.gives.iter().map(|value| DiagramDot {
        key: *value,
        name: value,
        place: DiagramDotPlace::Value,
        shows: DiagramDotShows::Always,
    }));
    let entries = step.reads.iter().map(|value| DiagramEntry {
        key: *value,
        name: value,
        renaming: renaming == Some((step.key, value)),
    });
    DiagramNode {
        key: step.key,
        at: step.at,
        width: WIDE,
        look: step.look,
        kind: step.key,
        words: step.words,
        dots,
        entries: entries.collect(),
    }
}

fn button(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn from(node: &'static str) -> Dot {
    DiagramDotOf { node, dot: "then" }
}

fn join(from_node: &'static str, to: &'static str) -> Join {
    DiagramJoin {
        from: from(from_node),
        to: DiagramEnd::Node(to),
    }
}

fn wire(from_node: &'static str, to: &'static str) -> Wire {
    Wire {
        join: join(from_node, to),
        bends: Vec::new(),
    }
}

/// The value of `node` that arrives in `to` by its own name.
fn value_join(node: &'static str, value: &'static str, to: &'static str) -> Join {
    DiagramJoin {
        from: DiagramDotOf { node, dot: value },
        to: DiagramEnd::Entry(to, value),
    }
}

fn nodes(keys: &[&'static str]) -> Picked {
    DiagramPicked::Nodes(keys.to_vec())
}

fn moved(key: &'static str, x: f32, y: f32) -> Act {
    DiagramAct::Move(DiagramLayout {
        nodes: vec![(key, Pos2::new(x, y))],
        bends: Vec::new(),
    })
}

fn chain() -> Page {
    let steps = [("a", 0.0, 0.0), ("b", 260.0, 0.0), ("c", 520.0, 0.0)];
    Page::new(&steps, &[("a", "b"), ("b", "c")])
}

/// The chain with `key` so low that what it shows only while picked falls under the frame.
fn at_the_foot(key: &str) -> Page {
    let mut page = chain();
    let low = page.rest().rect.bottom() - page.node(key).bottom();
    page.step(key).at.y += low - 1.0;
    page
}

/// Empty room of every page here.
const EMPTY: Pos2 = Pos2::new(700.0, 600.0);

#[test]
fn a_wire_arrives_at_the_side_of_a_node_it_comes_from() {
    let cases = [
        ("ahead", (400.0, 100.0), vec![]),
        ("below, and back", (0.0, 300.0), vec![]),
        ("above, and back", (0.0, -300.0), vec![]),
        (
            "under its dot, partly over the other",
            (150.0, 30.0),
            vec![],
        ),
        (
            "bent to come from above",
            (400.0, 200.0),
            vec![(480.0, 40.0)],
        ),
        (
            "bent to come from below",
            (400.0, 0.0),
            vec![(480.0, 300.0)],
        ),
        (
            "bent to come from the left",
            (400.0, 0.0),
            vec![(300.0, 200.0)],
        ),
    ];
    let sides = ["left", "top", "foot", "top", "top", "foot", "left"];
    for ((case, at, bends), side) in cases.into_iter().zip(sides) {
        let mut page = Page::new(&[("a", 0.0, 0.0), ("b", at.0, at.1)], &[("a", "b")]);
        page.wires[0].bends = bends.iter().map(|(x, y)| Pos2::new(*x, *y)).collect();
        let node = page.node("b");
        let end = *page.line("a").last().expect("a line");
        let near = |a: f32, b: f32| (a - b).abs() < 1.0;
        let arrives = match side {
            "left" => near(end.x, node.left()) && node.y_range().contains(end.y),
            "top" => near(end.y, node.top()) && node.x_range().contains(end.x),
            _ => near(end.y, node.bottom()) && node.x_range().contains(end.x),
        };
        assert!(
            arrives,
            "{case}: arrives at {end:?} of {node:?}, not its {side}"
        );
        assert_eq!(page.line("a")[0], page.dot("a", "then"), "{case}");
    }
}

/// A wire leads back when it returns to a node that had to be passed to get there, whichever start
/// began it. Its colour follows the wiring, and changes with a wire elsewhere.
#[test]
fn a_wire_that_leads_back_is_red_and_every_other_blue() {
    struct Case {
        what: &'static str,
        wires: &'static [(&'static str, &'static str)],
        back: &'static [(&'static str, &'static str)],
    }
    let cases = [
        Case {
            what: "a loop",
            wires: &[("start", "a"), ("a", "b"), ("b", "c"), ("c", "a")],
            back: &[("c", "a")],
        },
        Case {
            what: "a node that leads to itself",
            wires: &[("start", "a"), ("a", "a")],
            back: &[("a", "a")],
        },
        Case {
            what: "two ways that meet",
            wires: &[("start", "b"), ("other", "a"), ("a", "b")],
            back: &[],
        },
        Case {
            what: "a loop that another start enters halfway",
            wires: &[("start", "a"), ("a", "b"), ("b", "a"), ("other", "b")],
            back: &[],
        },
        Case {
            what: "a loop that a node no start leads to enters halfway",
            wires: &[("start", "a"), ("a", "b"), ("b", "a"), ("c", "b")],
            back: &[("b", "a")],
        },
        Case {
            what: "a loop that nothing leads to",
            wires: &[("a", "b"), ("b", "a")],
            back: &[("b", "a")],
        },
    ];
    for Case { what, wires, back } in cases {
        let steps = ["start", "other", "a", "b", "c"];
        let steps: Vec<_> = (steps.iter().enumerate())
            .map(|(index, key)| (*key, index as f32 * 200.0, index as f32 * 40.0))
            .collect();
        let mut page = Page::new(&steps, wires)
            .starting("start")
            .starting("other")
            .handing("c", &["who"], &["a", "b"]);
        for wire in page.rest().wires {
            if let DiagramEnd::Entry(..) = wire.join.to {
                assert_eq!(wire.stroke.color, WAY_OF_VALUE, "{what}: a value");
                continue;
            }
            let leads = (wire.join.from.node, *wire.join.to.node());
            let color = if back.contains(&leads) {
                WAY_BACK
            } else {
                WAY_ON
            };
            assert_eq!(wire.stroke.color, color, "{what}: {leads:?}");
        }
    }
}

#[test]
fn a_dot_that_is_seldom_needed_shows_while_its_node_is_picked_or_it_leads_somewhere() {
    let mut page = chain();
    let shows = |page: &mut Page| {
        let shown = page.rest();
        let mut dots = shown.dots.iter();
        dots.any(|(dot, _)| dot.node == "a" && dot.dot == "if unable")
    };
    assert!(!shows(&mut page), "at rest");
    let at = page.node("a").center();
    page.click(at);
    assert!(shows(&mut page), "picked");
    page.wires[0].join.from.dot = "if unable";
    page.click(EMPTY);
    assert_eq!(page.picked, Picked::default());
    assert!(shows(&mut page), "wired");
}

/// Everything about a node by the mouse.
#[test]
fn nodes_are_picked_moved_added_put_between_and_removed_by_the_mouse() {
    let mut page = chain();
    let at = page.node("b").center();
    assert_eq!(page.click(at), vec![DiagramAct::Pick(nodes(&["b"]))]);
    let at = page.node("c").center();
    page.press(at, PointerButton::Primary, Modifiers::COMMAND);
    assert_eq!(
        page.picked,
        nodes(&["b", "c"]),
        "the command key picks more"
    );
    page.click(EMPTY);
    assert_eq!(
        page.picked,
        Picked::default(),
        "a click beside them drops them"
    );

    let grip = page.grip("b");
    let acts = page.drag(grip, grip + Vec2::new(33.0, 128.0));
    assert_eq!(
        acts,
        vec![moved("b", 290.0, 130.0)],
        "by steps, once let go"
    );
    let grip = page.grip("b");
    page.hold(grip, grip + Vec2::new(100.0, 100.0));
    page.plain(Key::Escape);
    assert_eq!(page.let_go(grip), vec![], "a drag called off moves nothing");
    page.picked = nodes(&["a", "b"]);
    page.wires[0].bends = vec![Pos2::new(200.0, 60.0)];
    let grip = page.grip("a");
    page.drag(grip, grip + Vec2::new(0.0, 40.0));
    assert_eq!(page.step("a").at, Pos2::new(0.0, 40.0));
    assert_eq!(page.step("b").at, Pos2::new(290.0, 170.0));
    assert_eq!(page.wires[0].bends, vec![Pos2::new(200.0, 100.0)]);

    let from_dot = page.dot("c", "then");
    let ahead = EMPTY + Vec2::new(200.0, 0.0);
    let acts = page.drag(from_dot, ahead);
    let [DiagramAct::Add(add)] = &acts[..] else {
        panic!("a dot dragged onto empty room asks for a node: {acts:?}");
    };
    assert_eq!((add.from.clone(), add.before), (Some(from("c")), None));
    assert_eq!(add.screen, ahead);
    page.adding = None;
    page.steps.push(Step {
        key: "d",
        at: add.at,
        ..page.steps[0].clone()
    });
    page.wires.push(wire("c", "d"));
    let end = *page.line("c").last().expect("a line");
    assert!(
        end.distance(ahead) < 1.0,
        "it stands where the wire was let go"
    );
    page.steps.pop();
    page.wires.pop();
    page.frame(vec![button(EMPTY, true)], Modifiers::NONE);
    page.time += 1.0;
    page.frame(vec![button(EMPTY, false)], Modifiers::NONE);
    for pressed in [true, false, true, false] {
        page.frame(vec![button(EMPTY, pressed)], Modifiers::NONE);
    }
    let add = page.adding.clone().expect("a double click asks for a node");
    assert_eq!((add.from, add.before, add.screen), (None, None, EMPTY));

    let mut page = chain();
    let at = page.node("b").center();
    page.press(at, PointerButton::Secondary, Modifiers::NONE);
    page.click_on("Remove");
    assert_eq!(page.wiring(), [("a", "c")], "what led in and out is joined");
    assert_eq!(page.steps.len(), 2);

    let mut page = at_the_foot("c");
    let at = page.node("c").center();
    page.hold(at, at);
    assert_eq!(page.node("c").center().x, at.x);
    assert!(page.node("c").contains(at), "it stays under a held button");
    page.let_go(at);
    let foot = page.rest().rect.bottom();
    assert!(page.node("c").bottom() < foot, "all it shows is in view");
}

/// A node let go on a wire goes on it, where it loses no wire by that.
#[test]
fn a_node_dropped_on_a_wire_goes_between_the_two_it_joins() {
    type Wiring = &'static [(&'static str, &'static str)];
    let cases: [(&str, Wiring, Wiring); 4] = [
        ("a loose node", &[("a", "b")], &[("a", "x"), ("x", "b")]),
        (
            "one between two others, which are joined past it",
            &[("a", "b"), ("p", "x"), ("x", "q")],
            &[("a", "x"), ("p", "q"), ("x", "b")],
        ),
        (
            "one that would lose where it leads",
            &[("a", "b"), ("x", "q")],
            &[("a", "b"), ("x", "q")],
        ),
        ("one that the wire leads to", &[("a", "x")], &[("a", "x")]),
    ];
    for (what, wires, expected) in cases {
        let steps = [
            ("a", 0.0, 0.0),
            ("b", 600.0, 0.0),
            ("p", 0.0, 400.0),
            ("x", 300.0, 300.0),
            ("q", 600.0, 400.0),
        ];
        let mut page = Page::new(&steps, wires);
        let grip = page.grip("x");
        let line = page.line("a");
        let onto = if wires[0].1 == "b" {
            line[0].lerp(line[line.len() - 1], 0.6)
        } else {
            line[line.len() / 2]
        };
        page.drag(grip, onto);
        assert_eq!(page.wiring(), expected, "{what}");
        assert_ne!(page.step("x").at, Pos2::new(300.0, 300.0), "{what} moves");
    }
}

/// Everything about a node by the keys, once it has them.
#[test]
fn nodes_are_walked_moved_added_and_removed_by_the_keys() {
    let mut page = chain();
    let at = page.node("a").center();
    page.click(at);
    page.plain(Key::ArrowRight);
    assert_eq!(page.picked, nodes(&["b"]));
    page.plain(Key::ArrowRight);
    page.plain(Key::ArrowLeft);
    assert_eq!(page.picked, nodes(&["b"]));

    assert_eq!(
        page.key(Key::ArrowDown, Modifiers::ALT),
        vec![moved("b", 260.0, 10.0)]
    );
    page.key(Key::ArrowUp, Modifiers::ALT);

    page.key(Key::ArrowRight, Modifiers::COMMAND);
    assert_eq!(page.picked, nodes(&["c"]), "on along the wire");
    let acts = page.key(Key::ArrowRight, Modifiers::COMMAND);
    let [DiagramAct::Add(add)] = &acts[..] else {
        panic!("with no wire to follow a node is asked for: {acts:?}");
    };
    assert_eq!((add.from.clone(), add.before), (Some(from("c")), None));

    page.plain(Key::ArrowLeft);
    page.key(Key::Slash, Modifiers::COMMAND);
    let add = page.adding.clone().expect("a node is asked for");
    assert_eq!((add.from, add.before), (Some(from("b")), Some("c")));
    let room = Rect::from_min_size(add.at, Vec2::new(WIDE, 40.0));
    for step in &page.steps {
        let taken = Rect::from_min_size(step.at, Vec2::new(WIDE, 40.0));
        assert!(!room.intersects(taken), "the new node has room of its own");
    }

    page.plain(Key::Delete);
    assert_eq!(page.wiring(), [("a", "c")]);
    page.key(Key::Slash, Modifiers::COMMAND);
    let add = page.adding.clone().expect("a node is asked for");
    assert_eq!(add.from, None, "the diagram itself has the keys now");

    let mut page = at_the_foot("c");
    let at = page.node("b").center();
    page.click(at);
    page.plain(Key::ArrowRight);
    assert_eq!(page.picked, nodes(&["c"]));
    let foot = page.rest().rect.bottom();
    assert!(page.node("c").bottom() < foot, "all it shows is in view");
}

#[test]
fn removing_nodes_joins_what_one_wire_led_into_and_one_out_of() {
    type Wiring = &'static [(&'static str, &'static str)];
    let cases: [(&str, Wiring, &[&'static str], Wiring); 4] = [
        (
            "two in a row",
            &[("a", "b"), ("b", "c"), ("c", "d")],
            &["b", "c"],
            &[("a", "d")],
        ),
        (
            "one that two lead into",
            &[("a", "c"), ("b", "c"), ("c", "d")],
            &["c"],
            &[],
        ),
        (
            "one that leads back to where it came from",
            &[("a", "b"), ("b", "a")],
            &["b"],
            &[],
        ),
        (
            "the last of a chain",
            &[("a", "b"), ("b", "c")],
            &["c"],
            &[("a", "b")],
        ),
    ];
    for (what, wires, gone, expected) in cases {
        let steps = ["a", "b", "c", "d"];
        let steps: Vec<_> = (steps.iter().enumerate())
            .map(|(index, key)| (*key, index as f32 * 220.0, 0.0))
            .collect();
        let mut page = Page::new(&steps, wires).handing("a", &["who"], &["b", "c", "d"]);
        let at = page.node(gone[0]).center();
        page.click(at);
        page.picked = nodes(gone);
        page.plain(Key::Delete);
        assert_eq!(page.wiring(), expected, "{what}");
        assert_eq!(page.steps.len(), 4 - gone.len(), "{what}");
    }
}

#[test]
fn a_wire_is_led_by_dragging_its_dot() {
    let mut page = chain().starting("a");
    page.steps.push(Step {
        key: "d",
        at: Pos2::new(260.0, 300.0),
        ..page.steps[1].clone()
    });
    let cases = [
        ("onto a node", "c", "d", Some("d")),
        ("onto another node than it led to", "c", "b", Some("b")),
        ("onto the node it leads to", "c", "b", Some("b")),
        ("onto where things start", "d", "a", None),
        ("onto its own node", "d", "d", Some("d")),
    ];
    for (what, node, onto, leads_to) in cases {
        let dot = page.dot(node, "then");
        let to = page.node(onto).left_center() + Vec2::new(30.0, 0.0);
        page.drag(dot, to);
        let mut wires = page.wires.iter();
        let led = wires.find(|wire| wire.join.from.node == node);
        assert_eq!(led.map(|wire| *wire.join.to.node()), leads_to, "{what}");
    }
    let dot = page.dot("b", "then");
    page.hold(dot, EMPTY);
    page.plain(Key::Escape);
    assert_eq!(page.let_go(EMPTY), vec![], "one called off leads nowhere");
}

#[test]
fn a_wire_is_picked_bent_straightened_and_removed_by_the_mouse() {
    let mut page = chain();
    page.step("b").at = Pos2::new(600.0, 0.0);
    page.step("c").at = Pos2::new(600.0, 400.0);
    let line = page.line("a");
    let middle = line[0].lerp(line[1], 0.5);
    page.click(middle);
    assert_eq!(page.picked, DiagramPicked::Wire(join("a", "b")));

    page.drag(middle, middle + Vec2::new(0.0, 150.0));
    let [bend] = page.wires[0].bends[..] else {
        panic!("dragging a wire bends it: {:?}", page.wires[0]);
    };
    let shown = page.rest();
    assert_eq!(shown.bends.len(), 1);
    assert!(shown.bends[0].distance(middle + Vec2::new(0.0, 150.0)) < 1.0);
    assert!(
        page.line("a").contains(&shown.bends[0]),
        "it runs through it"
    );

    page.drag(shown.bends[0], shown.bends[0] + Vec2::new(50.0, 50.0));
    let further = page.wires[0].bends[0];
    assert_eq!(
        further - bend,
        Vec2::new(50.0, 50.0),
        "a bend is dragged on"
    );
    let at = page.rest().bends[0];
    page.drag(at, middle);
    assert_eq!(page.wires[0].bends, vec![], "back in line it bends no more");

    let line = page.line("a");
    page.click(line[0].lerp(line[1], 0.5));
    page.plain(Key::Delete);
    assert_eq!(page.wiring(), [("b", "c")]);
    let line = page.line("b");
    let at = line[line.len() / 2];
    page.press(at, PointerButton::Secondary, Modifiers::NONE);
    page.click_on("Remove");
    assert_eq!(page.wiring(), [], "a right click removes it too");
}

/// From a node its dots are reached by `Tab`, from a dot its wire by `Enter`, and `Esc` goes back.
#[test]
fn a_wire_is_reached_bent_and_removed_by_the_keys() {
    let mut page = chain();
    let at = page.node("a").center();
    page.click(at);
    page.plain(Key::Tab);
    page.plain(Key::Enter);
    assert_eq!(page.picked, DiagramPicked::Wire(join("a", "b")));

    page.key(Key::ArrowDown, Modifiers::ALT);
    page.key(Key::ArrowDown, Modifiers::ALT);
    let [bend] = page.wires[0].bends[..] else {
        panic!("the arrows bend it: {:?}", page.wires[0]);
    };
    let dot = Pos2::new(WIDE, 18.0);
    assert_eq!(
        bend.y - dot.y,
        20.0,
        "the second goes on with the same bend"
    );
    page.plain(Key::Delete);
    assert_eq!(page.wires[0].bends, vec![], "a bend is removed by itself");
    assert_eq!(page.wiring().len(), 2);

    page.plain(Key::Escape);
    assert_eq!(page.picked, nodes(&["a"]), "back to its dot");
    page.plain(Key::Delete);
    assert_eq!(page.wiring(), [("b", "c")], "a dot gives its wire up");
    page.plain(Key::Escape);
    page.plain(Key::ArrowRight);
    assert_eq!(page.picked, nodes(&["b"]), "back to its node");
}

#[test]
fn the_keys_go_into_the_fields_of_a_node_and_out_again() {
    let mut page = chain().with_ways("a", &["one", "two"]);
    page.wires[0].join.from.dot = "two";
    let at = page.grip("a");
    page.click(at);
    page.plain(Key::Enter);
    page.types("x");
    assert_eq!(page.step("a").typed, "x", "into the first field");

    let acts = page.key(Key::ArrowRight, Modifiers::COMMAND);
    let [DiagramAct::Add(add)] = &acts[..] else {
        panic!("the row's own dot leads nowhere yet: {acts:?}");
    };
    let one = DiagramDotOf {
        node: "a",
        dot: "one",
    };
    assert_eq!(add.from, Some(one));
    page.plain(Key::Escape);
    page.plain(Key::Delete);
    assert!(
        page.steps.iter().all(|step| step.key != "a"),
        "back on the node, which the key now removes"
    );

    let mut page = chain();
    let at = page.grip("a");
    page.click(at);
    page.plain(Key::Escape);
    assert_eq!(page.picked, Picked::default(), "out of the node");
    page.plain(Key::ArrowRight);
    assert_eq!(page.picked, nodes(&["a"]), "the diagram has the keys");

    let mut page = chain().with_ways("a", &["one", "two"]);
    page.wires[0].join.from.dot = "two";
    let two = page.dot("a", "two") - Vec2::new(60.0, 0.0);
    page.click(two);
    assert_eq!(
        page.picked,
        nodes(&["a"]),
        "clicking a field picks its node"
    );
    page.key(Key::ArrowRight, Modifiers::COMMAND);
    assert_eq!(
        page.picked,
        nodes(&["b"]),
        "on from the row the keys were in"
    );

    let mut page = at_the_foot("c").with_ways("c", &["one", "two"]);
    let at = page.node("c").center();
    page.click(at);
    page.step("c").ways = &["one", "two", "3", "4", "5", "6", "7", "8"];
    let foot = page.rest().rect.bottom();
    assert!(
        page.node("c").bottom() < foot,
        "it is seen whole as it grows"
    );
    page.frame = DiagramFrame::AsTall { most: 200.0 };
    for _ in 0..7 {
        page.plain(Key::Tab);
    }
    let frame = page.rest().rect;
    let (first, last) = (page.dot("c", "one"), page.dot("c", "8"));
    assert!(!frame.contains(first), "there is no room for all of it");
    assert!(frame.contains(last), "the field with the keys is in view");
}

#[test]
fn a_value_is_handed_by_dragging_its_dot_to_whatever_takes_it() {
    let steps = [
        ("a", 0.0, 0.0),
        ("b", 300.0, 0.0),
        ("c", 600.0, 0.0),
        ("d", 0.0, 200.0),
    ];
    let mut page = Page::new(&steps, &[]).with_ways("b", &["whom"]);
    page.step("a").gives = &["who"];
    page.step("d").gives = &["who"];
    page.step("b").reads = &["who"];
    page.step("c").reads = &["who"];
    page.refuses = "c";
    let entry = |page: &mut Page, node| {
        let shown = page.rest();
        let mut entries = shown.entries.into_iter();
        let own = entries.find(|(entry, _)| *entry.node() == node);
        own.expect("an entry").1 + Vec2::new(20.0, 0.0)
    };
    let field = page.dot("b", "whom") - Vec2::new(60.0, 0.0);
    let (taken, refused) = (entry(&mut page, "b"), entry(&mut page, "c"));
    let beside = page.node("b").left_top() + Vec2::new(60.0, 10.0);
    let who = DiagramDotOf {
        node: "a",
        dot: "who",
    };
    let hand = DiagramAct::Hand {
        from: who.clone(),
        node: "b",
        place: "whom",
    };
    let join = |node| DiagramAct::Join(value_join(node, "who", "b"));
    let cases = [
        ("onto an entry", "a", taken, Some(join("a"))),
        ("onto an entry it leads to", "a", taken, None),
        (
            "onto an entry another leads to",
            "d",
            taken,
            Some(join("d")),
        ),
        ("onto a field", "a", field, Some(hand)),
        ("onto an entry that refuses it", "a", refused, None),
        ("onto a node beside what takes it", "a", beside, None),
        ("onto empty room", "a", EMPTY, None),
    ];
    for (what, node, onto, does) in cases {
        let dot = page.dot(node, "who");
        page.hold(dot, onto);
        assert_eq!(page.view.handing().map(|dot| dot.node), Some(node));
        let mut acts = page.let_go(onto);
        acts.retain(|act| !matches!(act, DiagramAct::Pick(_)));
        assert_eq!(acts, Vec::from_iter(does), "{what}");
    }
    assert_eq!(page.view.handing(), None);
    assert_eq!(
        (page.readers("a"), page.readers("d")),
        (vec!["b"], vec!["b"])
    );
}

#[test]
fn one_of_many_wires_of_a_value_is_picked_bent_and_removed() {
    let many = || {
        let steps = [
            ("a", 0.0, 0.0),
            ("b", 500.0, 0.0),
            ("c", 500.0, 150.0),
            ("d", 500.0, 300.0),
        ];
        Page::new(&steps, &[("a", "b")]).handing("a", &["who"], &["b", "c", "d"])
    };
    let to = |reader| DiagramPicked::Wire(value_join("a", "who", reader));

    let mut page = many();
    let shown = page.rest();
    let wire = (shown.wires.iter()).find(|wire| wire.join == value_join("a", "who", "d"));
    let near_its_end = wire.expect("a wire").points.iter().rev().nth(3);
    let at = *near_its_end.expect("a line");
    page.click(at);
    assert_eq!(page.picked, to("d"));
    page.drag(at, at + Vec2::new(-60.0, 40.0));
    let bent: Vec<usize> = page.wires.iter().map(|wire| wire.bends.len()).collect();
    assert_eq!(bent, [0, 0, 0, 1]);
    page.plain(Key::Delete);
    page.plain(Key::Delete);
    assert_eq!(page.readers("a"), ["b", "c"]);

    let mut page = many();
    let at = page.node("a").center();
    page.click(at);
    page.plain(Key::Tab);
    page.plain(Key::ArrowDown);
    page.plain(Key::ArrowDown);
    page.plain(Key::Delete);
    assert_eq!(page.wires.len(), 4, "which of them isn't said");
    page.plain(Key::Enter);
    assert_eq!(page.picked, to("b"));
    page.plain(Key::ArrowDown);
    assert_eq!(page.picked, to("c"));
    page.key(Key::ArrowDown, Modifiers::ALT);
    let bent: Vec<usize> = page.wires.iter().map(|wire| wire.bends.len()).collect();
    assert_eq!(bent, [0, 0, 1, 0]);
    page.plain(Key::Escape);
    page.plain(Key::Delete);
    assert_eq!(page.readers("a"), ["b", "d"]);
    assert_eq!(page.wiring(), [("a", "b")], "what goes on stays as it is");
}

#[test]
fn an_entry_is_renamed_by_a_click_on_its_name_or_by_a_key() {
    let mut page = chain().handing("a", &["who"], &["b"]);
    let renamed = DiagramAct::Rename {
        node: "b",
        entry: "who",
    };
    let shown = page.rest();
    let name = shown.entries[0].1 + Vec2::new(25.0, 0.0);
    assert!(page.click(name).contains(&renamed));
    page.types("x");
    assert_eq!(page.renamed, "x", "the keys go into the field for it");
    for key in [Key::Enter, Key::Escape] {
        page.plain(key);
        assert_eq!(page.renaming, None);
        let acts = page.plain(Key::F2);
        assert_eq!(acts, std::slice::from_ref(&renamed), "and back after");
        page.types("y");
    }
    assert_eq!(page.renamed, "xyy");
}

#[test]
fn what_runs_and_the_wires_walked_are_marked_however_small_it_is_seen() {
    let mut page = chain().handing("a", &["who"], &["c"]);
    let wide = |page: &mut Page| -> Vec<f32> {
        let shown = page.rest();
        let zoom = page.view.zoom().0;
        let wires = shown.wires.iter();
        wires.map(|wire| wire.stroke.width * zoom).collect()
    };
    let running = |page: &Page| -> Vec<String> {
        let said = page.said.iter().map(|(said, ..)| said.clone());
        said.filter(|said| said.ends_with("running")).collect()
    };
    for frame in [DiagramFrame::AsTall { most: 500.0 }, DiagramFrame::Whole] {
        page.frame = frame;
        for far in [520.0, 6000.0] {
            page.step("c").at.x = far;
            page.view.fit();
            page.playing = None;
            let still = wide(&mut page);
            assert_eq!(running(&page), Vec::<String>::new());
            page.playing = Some(DiagramPlaying {
                running: Some("b"),
                walked: vec![join("a", "b"), value_join("a", "who", "c")],
            });
            let now = wide(&mut page);
            assert_eq!(running(&page), ["b , running"]);
            assert_eq!(now[1], still[1], "one not walked yet");
            for walked in [0, 2] {
                assert!(now[walked] >= 1.5_f32.max(still[walked] * 1.5), "{now:?}");
            }
        }
    }
}

/// Tidied up, the wires of one value are a trunk that branches: two of them share their way from
/// the dot until one leaves, and never meet again.
#[test]
fn tidying_up_makes_one_trunk_of_the_wires_of_a_value() {
    let steps = [
        ("talked", 0.0, 0.0),
        ("one", 0.0, 0.0),
        ("two", 0.0, 0.0),
        ("three", 0.0, 0.0),
        ("four", 0.0, 0.0),
        ("five", 0.0, 0.0),
        ("six", 0.0, 0.0),
    ];
    let wires = [
        ("talked", "one"),
        ("one", "two"),
        ("two", "three"),
        ("three", "four"),
    ];
    let mut page = Page::new(&steps, &wires).starting("talked");
    for (from, dot, to) in [("one", "if unable", "five"), ("two", "if unable", "six")] {
        page.join(DiagramJoin {
            from: DiagramDotOf { node: from, dot },
            to: DiagramEnd::Node(to),
        });
    }
    let readers = ["one", "two", "three", "four", "five", "six"];
    let mut page = page.handing("talked", &["who"], &readers);
    page.click_on("Tidy up");
    page.click_on("Fit");
    let shown = page.rest();
    let values: Vec<_> = (shown.wires.iter())
        .filter(|wire| wire.stroke.color == WAY_OF_VALUE && wire.points.len() < 12)
        .collect();
    assert!(values.len() >= 4, "those further off are led round");
    let along = |points: &[Pos2]| -> Vec<Pos2> {
        let stretches = points.windows(2);
        let each = |pair: &[Pos2]| {
            let (from, to) = (pair[0], pair[1]);
            (0..50).map(move |share| from.lerp(to, share as f32 / 50.0))
        };
        stretches.flat_map(each).collect()
    };
    for (index, wire) in values.iter().enumerate() {
        for other in &values[index + 1..] {
            let on_other = |at: &Pos2| {
                let mut stretches = other.points.windows(2);
                stretches.any(|pair| {
                    let room = Rect::from_two_pos(pair[0], pair[1]);
                    room.expand(1.0).contains(*at)
                })
            };
            let shared: Vec<bool> = along(&wire.points).iter().map(on_other).collect();
            let leaves = shared.iter().position(|shared| !shared);
            let leaves = leaves.expect("each goes its own way in the end");
            assert!(leaves > 0, "{:?} and {:?}", wire.join, other.join);
            assert!(
                shared[leaves..].iter().all(|shared| !shared),
                "{:?} and {:?} meet again",
                wire.join,
                other.join
            );
        }
    }
}

/// Tidied up, no node lies over another, each stands right of those that lead on to it, and no
/// wire runs through a node.
#[test]
fn tidying_up_lays_nodes_apart_and_wires_round_them() {
    let steps = [
        "talked", "near", "ask", "greet", "scold", "menu", "one", "two", "three", "deep", "deeper",
        "loose",
    ];
    let steps: Vec<_> = steps.iter().map(|key| (*key, 0.0, 0.0)).collect();
    let mut page = Page::new(&steps, &[])
        .starting("talked")
        .starting("near")
        .with_ways("ask", &["yes", "no"])
        .with_ways("menu", &["a", "b", "c", "d"]);
    let leads = [
        ("talked", "then", "ask"),
        ("near", "then", "menu"),
        ("ask", "yes", "greet"),
        ("ask", "no", "menu"),
        ("greet", "then", "scold"),
        ("scold", "then", "menu"),
        ("menu", "a", "one"),
        ("menu", "b", "two"),
        ("menu", "c", "three"),
        ("menu", "d", "deeper"),
        ("one", "then", "menu"),
        ("two", "then", "deep"),
        ("deep", "then", "deeper"),
        ("deeper", "then", "menu"),
        ("three", "then", "two"),
    ];
    page.wires = (leads.iter())
        .map(|(node, dot, to)| Wire {
            join: DiagramJoin {
                from: DiagramDotOf { node, dot },
                to: DiagramEnd::Node(to),
            },
            bends: Vec::new(),
        })
        .collect();
    let mut page = page.handing("talked", &["who"], &["greet", "menu", "two", "deeper"]);
    page.click_on("Tidy up");
    page.click_on("Fit");
    let shown = page.rest();
    for (index, (key, rect)) in shown.nodes.iter().enumerate() {
        for (other, taken) in &shown.nodes[index + 1..] {
            assert!(!rect.intersects(*taken), "{key} lies over {other}");
        }
    }
    let rect = |key: &str| {
        let mut nodes = shown.nodes.iter();
        nodes.find(|(node, _)| *node == key).expect("a node").1
    };
    for wire in &shown.wires {
        let (source, target) = (rect(wire.join.from.node), rect(wire.join.to.node()));
        if wire.stroke.color == WAY_ON {
            assert!(
                source.right() < target.left(),
                "{:?} leads right",
                wire.join
            );
        }
        for pair in wire.points.windows(2) {
            for share in 0..=40 {
                let at = pair[0].lerp(pair[1], share as f32 / 40.0);
                let mut nodes = shown.nodes.iter();
                let through = nodes.find(|(_, rect)| rect.shrink(1.0).contains(at));
                assert!(
                    through.is_none(),
                    "{:?} runs through {through:?}",
                    wire.join
                );
            }
        }
    }
    let before: Vec<Pos2> = page.steps.iter().map(|step| step.at).collect();
    page.click_on("Tidy up");
    let after: Vec<Pos2> = page.steps.iter().map(|step| step.at).collect();
    assert_eq!(before, after, "what is tidy stays as it is");
}

#[test]
fn the_wheel_zooms_only_with_the_command_key_and_a_node_stays_whole() {
    let mut page = chain().with_ways("b", &["one", "two"]);
    let full = page.node("b");
    let pointer = full.left_top();
    page.wheel(pointer, 60.0, Modifiers::NONE);
    assert_eq!(page.node("b"), full);
    assert!(page.scrolled.y > 0.0, "the wheel alone is the page's");
    let scrolled = page.scrolled;
    for (what, turn) in [("smaller", -160.0), ("larger", 260.0)] {
        page.wheel(pointer, turn, Modifiers::COMMAND);
        let zoom = page.view.zoom().0;
        assert!((zoom < 1.0) == (turn < 0.0), "{what}: {zoom}");
        let node = page.node("b");
        assert!((node.size() - full.size() * zoom).length() < 0.5, "{what}");
        assert!(
            node.left_top().distance(pointer) < 1.5,
            "{what} at the pointer"
        );
        let (row, dot) = (page.node("b"), page.dot("b", "two"));
        assert!(row.y_range().contains(dot.y), "{what}, with all its rows");
    }
    assert_eq!(page.scrolled, scrolled);
    for (name, larger) in [("Zoom out", false), ("Zoom in", true)] {
        let before = page.view.zoom();
        page.click_on(name);
        assert_eq!(page.view.zoom() > before, larger, "{name}");
    }
}

#[test]
fn a_diagram_larger_than_its_frame_is_dragged_about_seen_whole_small_and_fitted() {
    let mut page = chain();
    assert_eq!(page.rest().overview, None, "all of it is in view");
    page.step("c").at = Pos2::new(3000.0, 1500.0);
    let far = page.node("c");
    let frame = page.rest().rect;
    assert!(!frame.intersects(far));

    let at = page.node("a").min;
    page.drag(EMPTY, EMPTY - Vec2::new(200.0, 100.0));
    assert!((page.node("a").min - (at - Vec2::new(200.0, 100.0))).length() < 1.0);

    let overview = page.rest().overview.expect("a small view of the whole");
    page.click(overview.right_bottom() - Vec2::splat(6.0));
    let far = page.node("c");
    assert!(
        frame.contains_rect(far),
        "a press on it goes there: {far:?}"
    );

    page.click_on("Fit");
    let shown = page.rest();
    assert_eq!(shown.overview, None);
    for (key, rect) in &shown.nodes {
        assert!(shown.rect.contains_rect(*rect), "{key} is in view");
    }

    let mut page = chain();
    page.step("c").at = Pos2::new(3000.0, 1500.0);
    page.step("a").at.y = 600.0;
    let shown = page.rest();
    let corner = shown.overview.expect("a small view of the whole");
    assert!(corner.intersects(page.node("a")));
    let above = page.node("a").center_top() + Vec2::new(0.0, 8.0);
    page.click(above);
    let shown = page.rest();
    let overview = shown.overview.expect("in another corner");
    assert!(
        !overview.intersects(page.node("a")),
        "it hides no node that is worked on"
    );
}

#[test]
fn a_diagram_is_worked_where_it_shows_on_a_page_that_stands_elsewhere() {
    let mut page = chain();
    page.lifted = TSTransform::new(Vec2::new(60.0, 90.0), 0.8);
    let grip = page.node("b").left_top() + 0.8 * Vec2::new(17.0, 18.0);
    page.drag(grip, grip + 0.8 * Vec2::new(30.0, 120.0));
    assert_eq!(page.step("b").at, Pos2::new(290.0, 120.0));
    let node = page.node("b");
    page.wheel(node.left_top(), 160.0, Modifiers::COMMAND);
    let zoomed = page.node("b").left_top();
    assert!(zoomed.distance(node.left_top()) < 1.5, "{zoomed:?}");
}

#[test]
fn a_frame_is_as_tall_as_its_diagram_up_to_the_most_it_may_be() {
    let mut page = chain();
    page.frame = DiagramFrame::AsTall { most: 500.0 };
    let mut tall = |y: f32| {
        page.step("c").at = Pos2::new(520.0, y);
        let foot = page.node("c").bottom();
        let frame = page.rest().rect;
        (frame.height(), frame.bottom() - foot)
    };
    let (lower, _) = tall(200.0);
    let (higher, under) = tall(300.0);
    assert_eq!(higher - lower, 100.0);
    assert!(under > 0.0, "the lowest node is in it");
    assert_eq!(tall(900.0).0, 500.0);

    page.step("c").at.y = 200.0;
    page.view = DiagramView::default();
    let at_first = page.frame(Vec::new(), Modifiers::NONE);
    let later = page.rest();
    assert_eq!(at_first.rect, later.rect, "from the first frame it shows");
    assert_eq!(at_first.nodes, later.nodes);
}

#[test]
fn what_a_frame_that_grew_has_room_for_comes_into_view() {
    let mut page = chain();
    page.step("c").at.y = 400.0;
    page.frame = DiagramFrame::AsTall { most: 300.0 };
    page.rest();
    let empty = Pos2::new(700.0, 280.0);
    page.drag(empty, empty - Vec2::new(0.0, 150.0));
    let shown = page.rest();
    assert!(!shown.rect.contains_rect(page.node("a")));

    page.frame = DiagramFrame::Whole;
    let shown = page.rest();
    for (key, rect) in &shown.nodes {
        assert!(shown.rect.contains_rect(*rect), "{key} is in view");
    }
}

#[test]
fn a_node_is_found_by_its_words() {
    let mut page = chain();
    page.step("a").words = "Halt, the gate is shut";
    page.step("b").words = "The gate stands open";
    page.step("b").at = Pos2::new(3000.0, 0.0);
    page.step("c").words = "Go on";
    let at = page.node("a").center();
    page.click(at);
    page.key(Key::F, Modifiers::COMMAND);
    let shown = page.types("GATE");
    assert_eq!(shown.found, ["a", "b"]);
    page.plain(Key::Enter);
    let shown = page.rest();
    assert_eq!(shown.found, ["b", "a"]);
    let node = page.node("b");
    assert!(
        shown.rect.contains_rect(node),
        "the next is brought into view"
    );
    page.plain(Key::Escape);
    assert_eq!(page.picked, nodes(&["b"]), "and is gone on from");
    assert_eq!(page.rest().found, Vec::<&str>::new());
    page.plain(Key::Delete);
    assert_eq!(page.steps.len(), 2, "with the keys");

    page.key(Key::F, Modifiers::COMMAND);
    assert_eq!(page.types("no such words").found, Vec::<&str>::new());
}
