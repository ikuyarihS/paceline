//! What a screen reader hears (Windows UI Automation, through accesskit): the page's texts, headings, controls with their
//! names and states, and the words of every chart. Built only while something asks for it.
use super::ui::{Look, Node as Part, K};
use super::App;
use accesskit::{Action, ActionData, ActionHandler, ActionRequest, ActivationHandler, Live, Node, NodeId, Rect, Role, Toggled, Tree, TreeUpdate};
use accesskit_windows::Adapter;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};

const ROOT: NodeId = NodeId(1);
/// The adapter, and whether something listens.
pub struct Access(Adapter, bool);
/// The answer to WM_GETOBJECT; working it out can call the window again, so it is done when nothing is held.
pub struct Answer(Box<dyn FnOnce() -> LRESULT>);
impl Answer {
    pub fn reply(self) -> isize {
        (self.0)().0
    }
}

/// A control's own number: the same after every refresh, so a reader's place is kept.
fn number(id: &str) -> NodeId {
    NodeId(id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3)) | 1 << 63)
}
struct Hands;
impl ActionHandler for Hands {
    fn do_action(&mut self, r: ActionRequest) {
        super::post(move |a| {
            let mut id = None;
            a.root.walk(&mut |n| {
                if !n.id.is_empty() && number(&n.id) == r.target {
                    id = Some(n.id.clone());
                }
                true
            });
            let Some(id) = id else { return };
            match r.action {
                Action::Click => a.press(&id),
                Action::Focus => a.focus(&id),
                Action::ScrollIntoView => a.focus(&id),
                Action::SetValue => {
                    if let Some(ActionData::Value(t)) = r.data {
                        a.fill_in(&id, &t);
                    }
                }
                _ => {}
            }
        });
    }
}
struct First(Option<TreeUpdate>);
impl ActivationHandler for First {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.take()
    }
}

/// The page as a flat list in reading order: a window reader needs no nesting beyond it.
pub fn tree(a: &App) -> TreeUpdate {
    let k = (a.dpi / 96.0) as f64;
    let mut nodes: Vec<(NodeId, Node)> = Vec::new();
    let mut kids = Vec::new();
    let mut plain = 1u64;
    a.root.walk(&mut |n: &Part| {
        let words = n.words();
        // a drawing with places to click is read as a picture; a control beside it does the same
        let acts = n.act.is_some() && n.hit.is_none();
        let (role, label) = match &n.k {
            _ if acts && !n.id.is_empty() => {
                let look = if let K::Ctl { look, .. } = &n.k { *look } else { Look::Plain };
                let role = match look {
                    Look::Switch => Role::Switch,
                    Look::Tab => Role::Tab,
                    Look::Pill => Role::RadioButton,
                    Look::Combo => Role::ComboBox,
                    Look::Input => Role::TextInput,
                    Look::Check => Role::CheckBox,
                    _ => Role::Button,
                };
                (role, n.name.clone())
            }
            K::Text { .. } if !words.trim().is_empty() => (if n.level > 0 { Role::Heading } else { Role::Label }, words.clone()),
            K::Draw { .. } if !n.name.is_empty() => (Role::Image, n.name.clone()),
            _ => return true,
        };
        plain += 1;
        let id = if acts { number(&n.id) } else { NodeId(plain) };
        if nodes.iter().any(|(i, _)| *i == id) {
            return true;
        }
        let mut x = Node::new(role);
        if role == Role::Label { x.set_value(label) } else { x.set_label(label) }
        let (l, t) = (n.r.x as f64 * k, (n.r.y - a.scroll) as f64 * k);
        x.set_bounds(Rect { x0: l, y0: t, x1: l + n.r.w as f64 * k, y1: t + n.r.h as f64 * k });
        if n.level > 0 {
            x.set_level(n.level as usize);
        }
        if n.live {
            x.set_live(Live::Polite);
        }
        if let K::Ctl { look, text, on } = &n.k {
            match look {
                Look::Switch | Look::Pill | Look::Check => x.set_toggled(if *on { Toggled::True } else { Toggled::False }),
                Look::Tab => x.set_selected(*on),
                Look::Combo | Look::Input => x.set_value(text.clone()),
                _ => {}
            }
        }
        if acts {
            if n.off {
                x.set_disabled();
            } else {
                x.add_action(Action::Click);
                x.add_action(Action::Focus);
                if role == Role::TextInput {
                    x.add_action(Action::SetValue);
                }
            }
        }
        if !n.tip.is_empty() {
            x.set_description(n.tip.clone());
        }
        kids.push(id);
        nodes.push((id, x));
        // a control says its own words: what is drawn inside it is not read a second time
        n.act.is_none()
    });
    let mut root = Node::new(Role::Window);
    root.set_label("Paceline");
    root.set_children(kids);
    nodes.push((ROOT, root));
    let focus = if a.now.focus.is_empty() { ROOT } else { number(&a.now.focus) };
    let focus = if nodes.iter().any(|(i, _)| *i == focus) { focus } else { ROOT };
    TreeUpdate { nodes, tree: Some(Tree::new(ROOT)), focus }
}

impl Access {
    pub fn new(h: isize) -> Access {
        Access(Adapter::new(HWND(h as _), false, Hands), false)
    }
    pub fn update(&mut self, a: &App) {
        let e = self.0.update_if_active(|| tree(a));
        self.1 = e.is_some();
        if let Some(e) = e {
            e.raise();
        }
    }
    /// Somebody listens: what moves is told to them again and again.
    pub fn listens(&self) -> bool {
        self.1
    }
    pub fn window_focus(&mut self, on: bool) {
        if let Some(e) = self.0.update_window_focus_state(on) {
            e.raise();
        }
    }
    pub fn object(&mut self, a: &App, w: usize, l: isize) -> Option<Answer> {
        let r = self.0.handle_wm_getobject(WPARAM(w), LPARAM(l), &mut First(Some(tree(a))))?;
        Some(Answer(Box::new(move || r.into())))
    }
}
