//! Where the source says what the editors change: the declaration of an
//! object, and the places that connect one object to another.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Context, Result, bail};
use loxone_config::logic::{
    ArgItem, Binding, BindingKind, BlockDecl, ExternDecl, Item, MatchSpec, Module, PortRef,
    RemovedDecl, TemplateDecl, TemplateParam, Value, WireDecl,
};
use loxone_config::port_names::{key_or_raw, name_of};

use super::workspace::{Compiled, Workspace};
use crate::logic::Logic;

/// The source writes a template's block as `hall.lc`, the lockfile as `hall_lc`.
pub fn flat(slug: &str) -> String {
    slug.replace('.', "_")
}

/// Where the source declares an object.
#[derive(Debug, Clone, PartialEq)]
pub enum Decl {
    /// A block or `extern`: file and item
    Own { file: usize, item: usize },
    /// A block of a template: the instance, and the block's name in there
    Template {
        file: usize,
        item: usize,
        template: String,
        block: String,
    },
}

/// A statement that connects an output to an input.
#[derive(Debug, Clone, PartialEq)]
pub struct Site {
    file: usize,
    item: usize,
    /// The argument; `None` for a `<-` statement
    arg: Option<usize>,
    /// The object connected, behind its references
    pub from: String,
    /// The inputs it reaches: object and port key
    pub to: Vec<(String, String)>,
}

pub struct Parts<'a> {
    logic: &'a Logic,
    pub files: Vec<(String, Module)>,
    uuids: HashMap<String, String>,
    templates: BTreeMap<String, TemplateDecl>,
    touched: BTreeSet<usize>,
}

/// An argument that is one output, without logic.
fn output(kind: &BindingKind) -> Option<PortRef> {
    match kind {
        BindingKind::Wire(p) => Some(p.clone()),
        BindingKind::Param(Value::Ref(slug)) => Some(PortRef {
            slug: slug.clone(),
            port: String::new(),
        }),
        _ => None,
    }
}

impl<'a> Parts<'a> {
    pub fn new(ws: &Workspace, c: &Compiled, logic: &'a Logic) -> Result<Parts<'a>> {
        let files = ws.fragments()?;
        let uuids = (c.lock.objects.iter().map(|(s, o)| (s, &o.uuid)))
            .chain(c.lock.externals.iter().map(|(s, o)| (s, &o.uuid)))
            .map(|(s, u)| (flat(s), u.to_string()))
            .collect();
        let templates = files
            .iter()
            .flat_map(|(_, m)| &m.items)
            .filter_map(|i| match i {
                Item::Template(t) => Some((t.name.clone(), t.clone())),
                _ => None,
            })
            .collect();
        Ok(Parts {
            logic,
            files,
            uuids,
            templates,
            touched: BTreeSet::new(),
        })
    }

    /// Write the files that changed.
    pub fn store(self, ws: &mut Workspace) {
        for (i, (name, m)) in self.files.into_iter().enumerate() {
            if self.touched.contains(&i) {
                ws.files.insert(name, m.to_text());
            }
        }
    }

    pub fn touch(&mut self, file: usize) -> &mut Module {
        self.touched.insert(file);
        &mut self.files[file].1
    }

    pub fn template(&self, name: &str) -> Option<&TemplateDecl> {
        self.templates.get(name)
    }

    /// The file and item that define a template.
    pub fn template_at(&self, name: &str) -> Option<(usize, usize)> {
        self.files.iter().enumerate().find_map(|(f, (_, m))| {
            m.items
                .iter()
                .position(|i| matches!(i, Item::Template(t) if t.name == name))
                .map(|i| (f, i))
        })
    }

    /// The instances of a template: file, item and name.
    pub fn instances(&self, template: &str) -> Vec<(usize, usize, String)> {
        let mut out = Vec::new();
        for (f, (_, m)) in self.files.iter().enumerate() {
            for (i, item) in m.items.iter().enumerate() {
                if let Item::Block(b) | Item::Instance(b) = item
                    && b.block_type == template
                {
                    out.push((f, i, b.slug.clone()));
                }
            }
        }
        out
    }

    pub fn uuid(&self, slug: &str) -> Option<&str> {
        self.uuids.get(&flat(slug)).map(String::as_str)
    }

    /// The object an output belongs to, behind aliases and references.
    fn owner(&self, p: &PortRef) -> Option<String> {
        if p.port.is_empty() {
            let alias = self
                .files
                .iter()
                .flat_map(|(_, m)| &m.items)
                .find_map(|i| match i {
                    Item::Let(l) if l.name == p.slug => match &l.value {
                        Value::Port(p) => Some(p.clone()),
                        _ => None,
                    },
                    _ => None,
                });
            if let Some(p) = alias.filter(|a| a.slug != p.slug) {
                return self.owner(&p);
            }
        }
        let uuid = self.uuid(&p.slug)?;
        Some(self.logic.resolve_center(uuid).to_string())
    }

    fn type_of(&self, uuid: &str) -> &str {
        self.logic.blocks.get(uuid).map_or("", |b| &b.typ)
    }

    /// The inputs an object's port name stands for.
    fn inputs(&self, slug: &str, port: &str) -> Vec<(String, String)> {
        let Some(uuid) = self.uuid(slug) else {
            return Vec::new();
        };
        vec![(
            uuid.to_string(),
            key_or_raw(self.type_of(uuid), port).to_string(),
        )]
    }

    /// The ports of a template's blocks that a parameter reaches.
    pub fn fed(&self, t: &TemplateDecl, param: &str) -> Vec<(String, String)> {
        let is = |p: &PortRef| p.slug == param && p.port.is_empty();
        let mut out = Vec::new();
        for i in &t.body {
            match i {
                Item::Block(b) | Item::Instance(b) => {
                    for x in b.bindings() {
                        if output(&x.kind).is_some_and(|p| is(&p)) {
                            out.push((b.slug.clone(), x.port.clone()));
                        }
                    }
                }
                Item::Wire(w) if is(&w.from) => out.push((w.to.slug.clone(), w.to.port.clone())),
                _ => {}
            }
        }
        out
    }

    fn reached(&self, b: &BlockDecl, port: &str) -> Vec<(String, String)> {
        match self.template(&b.block_type) {
            Some(t) => self
                .fed(t, port)
                .into_iter()
                .flat_map(|(block, port)| self.inputs(&format!("{}.{block}", b.slug), &port))
                .collect(),
            None => self.inputs(&b.slug, port),
        }
    }

    /// Every plain connection the source makes.
    pub fn sites(&self) -> Vec<Site> {
        let mut out = Vec::new();
        for (file, (_, m)) in self.files.iter().enumerate() {
            for (item, i) in m.items.iter().enumerate() {
                let mut site = |arg, from: Option<PortRef>, to: Vec<(String, String)>| {
                    if let Some(from) = from.and_then(|p| self.owner(&p))
                        && !to.is_empty()
                    {
                        out.push(Site {
                            file,
                            item,
                            arg,
                            from,
                            to,
                        });
                    }
                };
                match i {
                    Item::Extern(e) => {
                        for (n, a) in e.args.iter().enumerate() {
                            if let ArgItem::Binding(x) = a {
                                site(Some(n), output(&x.kind), self.inputs(&e.slug, &x.port));
                            }
                        }
                    }
                    Item::Block(b) | Item::Instance(b) => {
                        for (n, a) in b.args.iter().enumerate() {
                            if let ArgItem::Binding(x) = a {
                                site(Some(n), output(&x.kind), self.reached(b, &x.port));
                            }
                        }
                    }
                    Item::Wire(w) => site(
                        None,
                        Some(w.from.clone()),
                        self.inputs(&w.to.slug, &w.to.port),
                    ),
                    _ => {}
                }
            }
        }
        out
    }

    /// Take these connections out of the source.
    pub fn disconnect(&mut self, mut sites: Vec<Site>) {
        // from the end, so that the others stay where they are
        sites.sort_by_key(|s| std::cmp::Reverse((s.file, s.item, s.arg)));
        for s in sites {
            let m = self.touch(s.file);
            match (&mut m.items[s.item], s.arg) {
                (Item::Extern(ExternDecl { args, .. }), Some(a))
                | (Item::Block(BlockDecl { args, .. }), Some(a))
                | (Item::Instance(BlockDecl { args, .. }), Some(a)) => {
                    args.remove(a);
                }
                _ => {
                    m.items.remove(s.item);
                }
            }
        }
    }

    pub fn find(&self, uuid: &str) -> Option<Decl> {
        let is = |slug: &str| self.uuid(slug) == Some(uuid);
        for (file, (_, m)) in self.files.iter().enumerate() {
            for (item, i) in m.items.iter().enumerate() {
                match i {
                    Item::Extern(e) if is(&e.slug) => return Some(Decl::Own { file, item }),
                    Item::Block(b) | Item::Instance(b) => {
                        let Some(t) = self.template(&b.block_type) else {
                            if is(&b.slug) {
                                return Some(Decl::Own { file, item });
                            }
                            continue;
                        };
                        let block = t.body.iter().find_map(|i| match i {
                            Item::Block(x) | Item::Instance(x)
                                if is(&format!("{}.{}", b.slug, x.slug)) =>
                            {
                                Some(x.slug.clone())
                            }
                            _ => None,
                        });
                        if let Some(block) = block {
                            return Some(Decl::Template {
                                file,
                                item,
                                template: t.name.clone(),
                                block,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }

    fn slug_at(&self, file: usize, item: usize) -> Option<&str> {
        match &self.files[file].1.items[item] {
            Item::Extern(e) => Some(&e.slug),
            Item::Block(b) | Item::Instance(b) => Some(&b.slug),
            _ => None,
        }
    }

    /// The name of an object in the source.
    pub fn name_of(&self, uuid: &str) -> Option<String> {
        Some(match self.find(uuid)? {
            Decl::Own { file, item } => self.slug_at(file, item)?.to_string(),
            Decl::Template {
                file, item, block, ..
            } => format!("{}.{block}", self.slug_at(file, item)?),
        })
    }

    /// The name of an object in the source, which gets one if it has none.
    /// A new declaration goes into `file`.
    pub fn name(&mut self, uuid: &str, file: usize) -> Result<String> {
        if let Some(n) = self.name_of(uuid) {
            return Ok(n);
        }
        let b = self
            .logic
            .blocks
            .get(uuid)
            .context("The Miniserver does not have this")?;
        let words = format!("{} {}", b.device.as_deref().unwrap_or(""), b.title);
        let slug = self.free(&words);
        let item = Item::Extern(ExternDecl {
            slug: slug.clone(),
            block_type: b.typ.clone(),
            match_spec: MatchSpec::Uuid(uuid.to_string()),
            room: None,
            category: None,
            device: None,
            args: Vec::new(),
            comment: None,
            close_comment: None,
        });
        self.uuids.insert(slug.clone(), uuid.to_string());
        self.touch(file).items.push(item);
        Ok(slug)
    }

    /// A name nothing has yet.
    pub fn free(&self, words: &str) -> String {
        let mut base = String::new();
        for ch in words.to_lowercase().chars() {
            match ch {
                'ä' => base.push_str("ae"),
                'ö' => base.push_str("oe"),
                'ü' => base.push_str("ue"),
                'ß' => base.push_str("ss"),
                c if c.is_ascii_alphanumeric() => base.push(c),
                _ if base.ends_with('_') => {}
                _ => base.push('_'),
            }
        }
        let base = base.trim_matches('_');
        let base = match base.chars().next() {
            Some(c) if c.is_ascii_alphabetic() => base.to_string(),
            _ => format!("x_{base}"),
        };
        let taken = |s: &str| {
            self.uuids.contains_key(s)
                || loxone_config::logic::valid_slug(s).is_err()
                || self.files.iter().any(|(_, m)| {
                    m.names_object(s)
                        || m.rule_decls().any(|r| r.slug == s)
                        || m.items.iter().any(|i| match i {
                            Item::Let(l) => l.name == s,
                            Item::Schedule(x) => x.name == s,
                            Item::Removed(RemovedDecl { slug, .. }) => slug == s,
                            _ => false,
                        })
                })
        };
        (1..)
            .map(|i| match i {
                1 => base.clone(),
                i => format!("{base}_{i}"),
            })
            .find(|s| !taken(s))
            .expect("unbounded")
    }

    /// Connect an output to an input (its port key).
    pub fn connect(&mut self, from: &str, output: &str, to: &str, key: &str) -> Result<()> {
        let port = name_of(self.type_of(to), key).to_string();
        let decl = match self.find(to) {
            Some(d) => d,
            None => {
                // next to what it comes from
                let file = match self.find(from) {
                    Some(Decl::Own { file, .. } | Decl::Template { file, .. }) => file,
                    None => self.files.len().saturating_sub(1),
                };
                if self.files.is_empty() {
                    bail!("The project has no source");
                }
                self.name(to, file)?;
                self.find(to).expect("just declared")
            }
        };
        let (Decl::Own { file, item } | Decl::Template { file, item, .. }) = decl;
        let source = PortRef {
            slug: self.name(from, file)?,
            port: output.to_string(),
        };
        let binding = |port: String| {
            ArgItem::Binding(Binding {
                port,
                kind: BindingKind::Wire(source.clone()),
                comment: None,
            })
        };
        let param = match &decl {
            Decl::Own { .. } => Some(port.clone()),
            Decl::Template {
                template, block, ..
            } => self.template(template).and_then(|t| {
                let only = [(block.clone(), port.clone())];
                t.params
                    .iter()
                    .filter(|p| matches!(p, TemplateParam::Input { .. }))
                    .map(|p| p.name().to_string())
                    .find(|p| self.fed(t, p) == only)
            }),
        };
        let m = self.touch(file);
        match (&mut m.items[item], param, &decl) {
            (
                Item::Extern(ExternDecl { args, .. })
                | Item::Block(BlockDecl { args, .. })
                | Item::Instance(BlockDecl { args, .. }),
                Some(p),
                _,
            ) => {
                // after the others at this input
                let at = args
                    .iter()
                    .rposition(|a| matches!(a, ArgItem::Binding(b) if b.port == p))
                    .map_or(args.len(), |i| i + 1);
                args.insert(at, binding(p));
            }
            (Item::Block(b) | Item::Instance(b), None, Decl::Template { block, .. }) => {
                let wire = Item::Wire(WireDecl {
                    to: PortRef {
                        slug: format!("{}.{block}", b.slug),
                        port,
                    },
                    from: source.clone(),
                    comment: None,
                });
                m.items.insert(item + 1, wire);
            }
            _ => unreachable!("find points at a declaration"),
        }
        Ok(())
    }
}
