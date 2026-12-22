//! A read-only semantic projection of the visible view, not an OS accessibility bridge.
use super::{
    A11yNode, A11yRole, A11ySpec, CellValue, ComponentKey, ComponentSpec, ComponentVisualState,
    ControlSpec, Orientation, ViewHost,
};

/// Structural identity. Table indices are valid only within one snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VisibleA11yId {
    /// Component in the spec (never a tab alias).
    Component(ComponentKey),
    /// Strip and tab key.
    Tab(ComponentKey, ComponentKey),
    /// Table header row.
    Header(ComponentKey),
    /// Header column.
    Column(ComponentKey, usize),
    /// Table and data row.
    Row(ComponentKey, usize),
    /// Table, data row and column.
    Cell(ComponentKey, usize, usize),
}

/// Current visible semantics. Non-applicable properties are absent.
#[derive(Clone, Debug, PartialEq)]
pub struct VisibleA11yNode {
    /// Structural, not string-concatenated.
    pub id: VisibleA11yId,
    /// Explicit role or component default.
    pub role: A11yRole,
    /// Accessible name.
    pub name: Option<String>,
    /// Static cell content or current plain-domain control value.
    pub value: Option<CellValue>,
    /// Only the visible subtree, in declaration order.
    pub children: Vec<Self>,
    /// Selectable row or tab state.
    pub selected: Option<bool>,
    /// Effective input availability.
    pub enabled: Option<bool>,
    /// Toggle state.
    pub checked: Option<bool>,
    /// Validation message, independent of availability.
    pub error: Option<String>,
    /// Effective control orientation.
    pub orientation: Option<Orientation>,
    /// Lower bound of the effective range.
    pub min: Option<f64>,
    /// Upper bound of the effective range.
    pub max: Option<f64>,
    /// Static value text; not the draft of a text input.
    pub value_text: Option<String>,
}

use A11yRole as Role;
use ComponentSpec as C;
use VisibleA11yId as Id;
use VisibleA11yNode as Node;

impl Node {
    fn new(id: Id, role: Role) -> Self {
        Self {
            id,
            role,
            name: None,
            value: None,
            children: vec![],
            selected: None,
            enabled: None,
            checked: None,
            error: None,
            orientation: None,
            min: None,
            max: None,
            value_text: None,
        }
    }

    fn from_static(id: Id, node: A11yNode) -> Self {
        Self {
            name: node.name,
            value: node.value,
            ..Self::new(id, node.role)
        }
    }

    fn decorate(mut self, a: &A11ySpec, v: &ComponentVisualState) -> Self {
        self.role = a.role.unwrap_or(self.role);
        if let Some(name) = &a.label {
            self.name = Some(name.clone());
        }
        self.error.clone_from(&v.error);
        self.value_text.clone_from(&a.value_text);
        self
    }

    fn apply_control(&mut self, host: &ViewHost, c: &ControlSpec, toggle: bool) {
        let display = host.observe(&c.key).and_then(|s| s.display);
        self.enabled = host.input_enabled(&c.key);
        self.value = display.as_ref().map(|v| CellValue::Number(v.plain));
        if toggle {
            self.checked = display.map(|v| v.normalized >= 0.5);
        }
        self.orientation = Some(c.a11y.orientation.unwrap_or(c.orientation));
        let (min, max) = c
            .a11y
            .value_min
            .zip(c.a11y.value_max)
            .filter(|(l, h)| l.is_finite() && h.is_finite() && l < h)
            .unwrap_or((c.descriptor.min, c.descriptor.max));
        self.min = Some(min);
        self.max = Some(max);
    }
}

impl ViewHost {
    /// Read current visibility, optimistic selection and control display
    /// without mutating command state or draining notifications. Non-RT.
    #[must_use]
    pub fn visible_a11y_tree(&self) -> Option<VisibleA11yNode> {
        self.visible_node(&self.spec()?.root)
    }

    fn visible_node(&self, s: &ComponentSpec) -> Option<Node> {
        let k = s.key();
        let make = |role| Node::new(Id::Component(k.clone()), role);
        let node = match s {
            C::Panel(p) => {
                let mut n = make(Role::Group);
                n.name.clone_from(&p.title);
                n.children = p
                    .children
                    .iter()
                    .map(|c| self.visible_node(c))
                    .collect::<Option<_>>()?;
                n.decorate(&p.a11y, &p.visual)
            }
            C::Split(s) | C::DockSplit { split: s, .. } => {
                let mut n = make(Role::Group);
                n.children = s
                    .children
                    .iter()
                    .map(|c| self.visible_node(c))
                    .collect::<Option<_>>()?;
                n.orientation = Some(s.a11y.orientation.unwrap_or(match s.axis {
                    crate::dock::Axis::Horizontal => Orientation::Horizontal,
                    crate::dock::Axis::Vertical => Orientation::Vertical,
                }));
                n.decorate(&s.a11y, &s.visual)
            }
            C::Tabs(t) | C::DockTabs { tabs: t, .. } => {
                let mut n = make(Role::TabList);
                let current = self.observe(k)?.selected?;
                for (i, tab) in t.tabs.iter().enumerate() {
                    let mut child = Node::new(Id::Tab(k.clone(), tab.key.clone()), Role::Tab);
                    child.selected = Some(current == i);
                    child.enabled = Some(t.selection.is_some());
                    child.name = Some(tab.title.clone());
                    if current == i {
                        child.children.push(self.visible_node(&tab.child)?);
                    }
                    n.children.push(child);
                }
                n.decorate(&t.a11y, &t.visual)
            }
            C::Fader(c) | C::Knob(c) | C::Seek(c) | C::Toggle(c) => {
                let toggle = matches!(s, C::Toggle(_));
                let mut n = make(if toggle { Role::Switch } else { Role::Slider });
                n.apply_control(self, c, toggle);
                n.decorate(&c.a11y, &c.visual)
            }
            C::Waveform(v) => make(Role::Img).decorate(&v.a11y, &v.visual),
            C::Meter(v) => make(Role::Img).decorate(&v.a11y, &v.visual),
            C::TimeAxis(v) => make(Role::Img).decorate(&v.a11y, &v.visual),
            C::Spectrogram(v) => make(Role::Img).decorate(&v.a11y, &v.visual),
            C::ImageSlot(v) => make(Role::Img).decorate(&v.a11y, &v.visual),
            C::NativeSlot(v) => make(Role::Group).decorate(&v.a11y, &v.visual),
            C::Label(v) => Node::from_static(Id::Component(k.clone()), s.a11y_node()?)
                .decorate(&v.a11y, &v.visual),
            C::Button(v) => {
                let mut n = Node::from_static(Id::Component(k.clone()), s.a11y_node()?);
                n.enabled = self.input_enabled(k);
                n.decorate(&v.a11y, &v.visual)
            }
            C::TextArea(v) => {
                let mut n = Node::from_static(Id::Component(k.clone()), s.a11y_node()?);
                n.enabled = self.input_enabled(k);
                n.decorate(&v.a11y, &v.visual)
            }
            C::Input(v) => {
                let mut n = Node::from_static(Id::Component(k.clone()), s.a11y_node()?);
                n.enabled = self.input_enabled(k);
                n.decorate(&v.a11y, &v.visual)
            }
            C::Table(v) => {
                let mut tree = s.a11y_node()?;
                let rows = std::mem::take(&mut tree.children);
                let mut n = Node::from_static(Id::Component(k.clone()), tree);
                let selected = self.observe(k)?.selected;
                n.enabled = self.input_enabled(k);
                for (i, mut row) in rows.into_iter().enumerate() {
                    let cells = std::mem::take(&mut row.children);
                    let data = i.checked_sub(1);
                    let id = data.map_or_else(|| Id::Header(k.clone()), |r| Id::Row(k.clone(), r));
                    let mut line = Node::from_static(id, row);
                    if v.selection.is_some() {
                        line.selected = data.map(|r| Some(r) == selected);
                    }
                    for (j, cell) in cells.into_iter().enumerate() {
                        let id = data.map_or_else(
                            || Id::Column(k.clone(), j),
                            |r| Id::Cell(k.clone(), r, j),
                        );
                        line.children.push(Node::from_static(id, cell));
                    }
                    n.children.push(line);
                }
                n.decorate(&v.a11y, &v.visual)
            }
        };
        Some(node)
    }
}
