//! A flat DOM for `html5ever`. Nodes live in one `Vec`, so a hostile,
//! deeply nested document cannot overflow the stack when it is dropped.

use html5ever::interface::tree_builder::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{
    Attribute, ExpandedName, LocalName, ParseOpts, Parser, QualName, local_name, ns, parse_fragment,
};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Limits on elements, not on text. The browser cleaner has the same limits,
/// and `tests/limit-cases.json` checks both.
const MAX_DEPTH: usize = 200;
const MAX_ELEMENTS: usize = 200_000;
/// The limits are checked after each part of this many bytes.
const CHUNK: usize = 1024;

pub(crate) enum Data {
    Text(String),
    Element { name: Rc<QualName>, attrs: Attrs },
    Other,
}

pub(crate) struct Attrs(Vec<(LocalName, String)>);

impl Attrs {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(n, _)| &**n == name)
            .map(|(_, v)| v.as_str())
    }
}

pub(crate) struct Node {
    parent: Option<usize>,
    depth: usize,
    pub children: Vec<usize>,
    pub data: Data,
}

pub(crate) struct Dom {
    nodes: Vec<Node>,
}

impl Dom {
    /// Parse as the content of `<body>`. `None` means that the input is
    /// nested too deeply or makes too many elements. The HTML parsing rules can
    /// take quadratic time and memory for such input.
    pub fn parse_untrusted(html: &str) -> Option<Self> {
        let too_complex = Rc::new(Cell::new(false));
        let mut parser = Self::parser(Rc::clone(&too_complex));
        let mut rest = html;
        while !rest.is_empty() {
            let (chunk, after) = rest.split_at(rest.floor_char_boundary(CHUNK));
            parser.process(chunk.into());
            if too_complex.get() {
                return None;
            }
            rest = after;
        }
        let dom = parser.finish();
        (!too_complex.get()).then_some(dom)
    }

    /// Parse HTML that `sanitize` wrote. Its depth is already limited.
    pub fn parse(clean: &str) -> Self {
        Self::parser(Rc::default()).one(clean)
    }

    fn parser(too_complex: Rc<Cell<bool>>) -> Parser<Sink> {
        let sink = Sink {
            nodes: RefCell::new(vec![Node::new(Data::Other)]),
            elements: Cell::new(0),
            too_complex,
        };
        let body = QualName::new(None, ns!(html), local_name!("body"));
        parse_fragment(sink, ParseOpts::default(), body, Vec::new(), true)
    }

    pub fn node(&self, id: usize) -> &Node {
        &self.nodes[id]
    }

    /// The top-level nodes. The parser puts them in one root element.
    pub fn top(&self) -> &[usize] {
        match self.nodes[0].children.first() {
            Some(&root) => &self.nodes[root].children,
            None => &[],
        }
    }
}

impl Node {
    fn new(data: Data) -> Self {
        Self {
            parent: None,
            depth: 0,
            children: Vec::new(),
            data,
        }
    }
    /// The tag name of an HTML element. SVG and MathML return `None`.
    pub fn tag(&self) -> Option<&str> {
        match &self.data {
            Data::Element { name, .. } if name.ns == ns!(html) => Some(&name.local),
            _ => None,
        }
    }
}

#[derive(Clone)]
struct Handle {
    id: usize,
    name: Rc<QualName>,
}

struct Sink {
    nodes: RefCell<Vec<Node>>,
    elements: Cell<usize>,
    too_complex: Rc<Cell<bool>>,
}

impl Sink {
    fn add(&self, data: Data) -> Handle {
        let name = match &data {
            Data::Element { name, .. } => Rc::clone(name),
            _ => Rc::new(QualName::new(None, ns!(), local_name!(""))),
        };
        let mut nodes = self.nodes.borrow_mut();
        nodes.push(Node::new(data));
        Handle {
            id: nodes.len() - 1,
            name,
        }
    }

    fn detach(&self, id: usize) {
        let mut nodes = self.nodes.borrow_mut();
        if let Some(parent) = nodes[id].parent.take()
            && let Some(at) = nodes[parent].children.iter().rposition(|&c| c == id)
        {
            nodes[parent].children.remove(at);
        }
    }

    fn set_depth(&self, nodes: &mut [Node], id: usize, parent: usize) {
        nodes[id].depth = nodes[parent].depth + 1;
        if nodes[id].depth > MAX_DEPTH && matches!(nodes[id].data, Data::Element { .. }) {
            self.too_complex.set(true);
        }
    }

    /// Insert before the child at `at`. Adjacent text is joined.
    fn insert(&self, parent: usize, at: usize, child: NodeOrText<Handle>) {
        let id = match child {
            NodeOrText::AppendNode(handle) => handle.id,
            NodeOrText::AppendText(text) => {
                let mut nodes = self.nodes.borrow_mut();
                if let Some(&previous) = at
                    .checked_sub(1)
                    .and_then(|before| nodes[parent].children.get(before))
                    && let Data::Text(existing) = &mut nodes[previous].data
                {
                    existing.push_str(&text);
                    return;
                }
                drop(nodes);
                self.add(Data::Text(text.to_string())).id
            }
        };
        let mut nodes = self.nodes.borrow_mut();
        self.set_depth(&mut nodes, id, parent);
        nodes[id].parent = Some(parent);
        nodes[parent].children.insert(at, id);
    }
}

impl TreeSink for Sink {
    type Handle = Handle;
    type Output = Dom;
    type ElemName<'a> = ExpandedName<'a>;

    fn finish(self) -> Dom {
        Dom {
            nodes: self.nodes.into_inner(),
        }
    }
    fn parse_error(&self, _: Cow<'static, str>) {}
    fn set_quirks_mode(&self, _: QuirksMode) {}
    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}
    fn get_document(&self) -> Handle {
        Handle {
            id: 0,
            name: Rc::new(QualName::new(None, ns!(), local_name!(""))),
        }
    }
    fn elem_name<'a>(&'a self, target: &'a Handle) -> ExpandedName<'a> {
        target.name.expanded()
    }
    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, _: ElementFlags) -> Handle {
        self.elements.set(self.elements.get() + 1);
        if self.elements.get() > MAX_ELEMENTS {
            self.too_complex.set(true);
        }
        self.add(Data::Element {
            name: Rc::new(name),
            attrs: Attrs(
                attrs
                    .into_iter()
                    .map(|a| (a.name.local, a.value.to_string()))
                    .collect(),
            ),
        })
    }
    fn create_comment(&self, _: StrTendril) -> Handle {
        self.add(Data::Other)
    }
    fn create_pi(&self, _: StrTendril, _: StrTendril) -> Handle {
        self.add(Data::Other)
    }
    /// Template content is always dropped, so it can hang on the template.
    fn get_template_contents(&self, target: &Handle) -> Handle {
        target.clone()
    }
    fn same_node(&self, x: &Handle, y: &Handle) -> bool {
        x.id == y.id
    }
    fn append(&self, parent: &Handle, child: NodeOrText<Handle>) {
        if let NodeOrText::AppendNode(node) = &child {
            self.detach(node.id);
        }
        let end = self.nodes.borrow()[parent.id].children.len();
        self.insert(parent.id, end, child);
    }
    fn append_before_sibling(&self, sibling: &Handle, child: NodeOrText<Handle>) {
        if let NodeOrText::AppendNode(node) = &child {
            self.detach(node.id);
        }
        let place = {
            let nodes = self.nodes.borrow();
            nodes[sibling.id].parent.and_then(|parent| {
                let at = nodes[parent]
                    .children
                    .iter()
                    .rposition(|&c| c == sibling.id)?;
                Some((parent, at))
            })
        };
        if let Some((parent, at)) = place {
            self.insert(parent, at, child);
        }
    }
    fn append_based_on_parent_node(
        &self,
        element: &Handle,
        previous: &Handle,
        child: NodeOrText<Handle>,
    ) {
        if self.nodes.borrow()[element.id].parent.is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(previous, child);
        }
    }
    fn add_attrs_if_missing(&self, target: &Handle, new: Vec<Attribute>) {
        if let Data::Element { attrs, .. } = &mut self.nodes.borrow_mut()[target.id].data {
            for attr in new {
                if attrs.get(&attr.name.local).is_none() {
                    attrs.0.push((attr.name.local, attr.value.to_string()));
                }
            }
        }
    }
    fn remove_from_parent(&self, target: &Handle) {
        self.detach(target.id);
    }
    fn reparent_children(&self, node: &Handle, new_parent: &Handle) {
        let mut nodes = self.nodes.borrow_mut();
        let moved = std::mem::take(&mut nodes[node.id].children);
        for &child in &moved {
            nodes[child].parent = Some(new_parent.id);
            self.set_depth(&mut nodes, child, new_parent.id);
        }
        nodes[new_parent.id].children.extend(moved);
    }
}
