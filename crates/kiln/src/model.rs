//! The instance model: a typed element tree built from JSON or XML, the same
//! shape regardless of the source format. FHIRPath and the validator walk it.

use crate::json::Pos;
use crate::structure::StructDef;
use std::sync::Arc;

pub type NodeId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primitive,
    Complex,
    Resource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Xml,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonPrim {
    None,
    String,
    Number,
    Bool,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    /// FHIR type code: "string", "HumanName", "Patient", "BackboneElement", ...
    pub type_code: String,
    pub kind: Kind,
    pub value: Option<String>,
    pub children: Vec<NodeId>,
    pub parent: Option<NodeId>,
    /// Index among same-named siblings when the element repeats (for paths).
    pub index: Option<usize>,
    pub pos: Pos,
    /// Definition used to parse this node: (StructureDefinition, element index).
    pub def: Option<(Arc<StructDef>, usize)>,
    /// Name as it appeared in the source (e.g. "valueQuantity").
    pub src_name: String,
    /// JSON type of a primitive's value as written (for type checks).
    pub json_prim: JsonPrim,
    /// For xhtml: raw XHTML text.
    pub xhtml: Option<String>,
    /// For the resource node: comments before? / for xml: namespace
    pub is_choice: bool,
}

#[derive(Debug, Clone)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub format: Format,
}

impl Tree {
    pub fn new(format: Format) -> Tree {
        Tree {
            nodes: Vec::new(),
            format,
        }
    }
    pub fn root(&self) -> NodeId {
        0
    }
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id]
    }
    pub fn add(&mut self, n: Node) -> NodeId {
        let id = self.nodes.len();
        let parent = n.parent;
        self.nodes.push(n);
        if let Some(p) = parent {
            self.nodes[p].children.push(id);
        }
        id
    }
    pub fn children_named<'a>(
        &'a self,
        id: NodeId,
        name: &'a str,
    ) -> impl Iterator<Item = NodeId> + 'a {
        self.nodes[id]
            .children
            .iter()
            .copied()
            .filter(move |&c| self.nodes[c].name == name)
    }
    pub fn child(&self, id: NodeId, name: &str) -> Option<NodeId> {
        self.children_named(id, name).next()
    }
    pub fn child_value(&self, id: NodeId, name: &str) -> Option<&str> {
        self.child(id, name)
            .and_then(|c| self.nodes[c].value.as_deref())
    }
    /// Nearest enclosing resource node (including self).
    pub fn resource_of(&self, mut id: NodeId) -> NodeId {
        loop {
            if self.nodes[id].kind == Kind::Resource {
                return id;
            }
            match self.nodes[id].parent {
                Some(p) => id = p,
                None => return id,
            }
        }
    }
    /// Enclosing resource of the enclosing resource (for contained / bundle entries).
    pub fn parent_resource(&self, id: NodeId) -> Option<NodeId> {
        let r = self.resource_of(id);
        self.nodes[r].parent.map(|p| self.resource_of(p))
    }

    /// FHIRPath-style location: Patient.name[0].given[1]
    pub fn path(&self, id: NodeId) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut cur = Some(id);
        while let Some(c) = cur {
            let n = &self.nodes[c];
            let p = n.parent;
            let mut s = n.name.clone();
            if let Some(i) = n.index {
                s.push_str(&format!("[{i}]"));
            }
            parts.push(s);
            cur = p;
        }
        parts.reverse();
        parts.join(".")
    }

    /// Resolve a simple dotted child path (no indexes) relative to a node.
    pub fn descend(&self, id: NodeId, path: &str) -> Vec<NodeId> {
        let mut cur = vec![id];
        for seg in path.split('.') {
            let mut next = vec![];
            for c in cur {
                next.extend(self.children_named(c, seg));
            }
            cur = next;
        }
        cur
    }
}
