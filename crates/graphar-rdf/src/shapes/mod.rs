//! A [`Schema`] from a shape document: SHACL ([`shacl`]) or ShEx ([`shex`]), kept with the
//! document ([`Shapes`]).
//!
//! **A shape is a type.** Every shape named by an IRI becomes a vertex type, and a node belongs to
//! the type of the shape it validates against, whatever its triples claim: `rdf:type` is a predicate
//! like any other. A shape that fixes it to one class (`rdf:type [c]` with exactly one value; in
//! SHACL a property shape on `rdf:type` with `sh:hasValue c` and `sh:maxCount 1`, or `sh:in (c)`
//! with `sh:minCount 1` and `sh:maxCount 1`) has that class, which the mapping writes as the
//! triples map's `rml:class` and no table stores. Targets (`sh:targetClass`, …) type nothing. Each
//! property of a shape whose path is one IRI becomes:
//!
//! - an **edge type** when its values must validate against another shape (`sh:node`, a ShEx
//!   shape reference): the destination is a type, not a class;
//! - a **column** of IRIs (`sh:nodeKind sh:IRI`, `sh:class`, a value set of IRIs, a reference to a
//!   shape no IRI names), of language-tagged strings (`rdf:langString`, `sh:languageIn`), or of
//!   literals of one datatype (`sh:datatype`).
//!
//! It is single-valued when its maximum is 1 and a set otherwise, and its minimum (`sh:minCount`,
//! ShEx `min`, 1 unless said) is the fewest values [`crate::write()`] places for a node. A maximum
//! of 0 forbids the predicate, and the document is refused: a property the shape forbids has no
//! column. Anything else a shape says (`sh:or`, inverse and sequence paths, value ranges,
//! patterns) types nothing and is not checked by placing: a shape here only decides where a triple
//! goes, and [`crate::write()`] refuses a graph with a triple that has no place, which is the
//! closed reading (`sh:closed`, ShEx `CLOSED`) of these shapes. Checking all of it is the
//! validator's ([`crate::validated()`]).
//!
//! **Order.** Types are in the order of their shapes' IRIs, and the columns and edge types of each
//! in the order of their predicates' IRIs: a function of the shapes, whichever language and syntax
//! states them, and not of the order a document happens to list them in.
//!
//! **Names.** A type is named by its shape's local name and a column or an edge type by its
//! predicate's, made a plain identifier; a name already taken gets `_2`, `_3`, … in that order.
//! The IRIs are the meaning and they are in the mapping, so two predicates with one local name
//! (`foaf:name`, `schema:name`) are two columns, `name` and `name_2`.

pub mod shacl;
pub mod shex;

use std::collections::HashSet;

use crate::SUBJECT;
use crate::schema::{Cardinality, Column, EdgeType, Error, Object, Schema, VertexType};
use crate::validate::Document;

/// What a property of a shape points at, before the shapes are matched to types.
#[derive(Clone, Debug)]
pub(crate) enum Target {
    /// A column of these objects.
    Column(Object),
    /// Values that validate against this shape.
    Shape(String),
}

/// A shape as both decoders read it.
#[derive(Clone, Debug)]
pub(crate) struct Shape {
    pub id: String,
    /// The one `rdf:type` the shape fixes.
    pub class: Option<String>,
    pub properties: Vec<Property>,
}

/// A property of a shape whose path is one IRI: its predicate, what its values are, how many one
/// node has at most, and at least.
#[derive(Clone, Debug)]
pub(crate) struct Property {
    pub predicate: String,
    pub target: Target,
    pub cardinality: Cardinality,
    pub min: u32,
}

/// A shape document: the [`Schema`] it describes, the shapes as rudof's validator runs them, which
/// [`crate::validated()`] types a graph by, and the document as it was read, which
/// [`crate::write()`] saves beside the graph.
#[derive(Debug)]
pub struct Shapes {
    schema: Schema,
    pub(crate) document: Document,
    syntax: Syntax,
    text: String,
}

/// The syntax a shape document is written in, and the file [`crate::write()`] saves it as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Syntax {
    /// A SHACL shapes graph in Turtle: [`crate::SHACL_FILE`].
    ShaclTurtle,
    /// A ShEx schema in ShExC, the compact syntax: [`crate::SHEXC_FILE`].
    ShExC,
    /// A ShEx schema in ShExJ, the JSON-LD form: [`crate::SHEXJ_FILE`].
    ShExJ,
}

impl Syntax {
    /// The name of the file the document is saved as beside the graph.
    #[must_use]
    pub fn file(self) -> &'static str {
        match self {
            Self::ShaclTurtle => crate::SHACL_FILE,
            Self::ShExC => crate::SHEXC_FILE,
            Self::ShExJ => crate::SHEXJ_FILE,
        }
    }
}

impl Shapes {
    /// The schema the shapes describe.
    #[must_use]
    pub fn schema(&self) -> &Schema {
        &self.schema
    }

    /// The IRI of the shape a vertex type is, by its label.
    #[must_use]
    pub fn shape(&self, label: &str) -> Option<&str> {
        self.schema.vertex(label)?.shape.as_deref()
    }

    /// The syntax the document is written in.
    #[must_use]
    pub fn syntax(&self) -> Syntax {
        self.syntax
    }

    /// The document, exactly as it was read.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The shape of each vertex type, in the schema's order: every type of these shapes has one.
    pub(crate) fn ids(&self) -> Vec<String> {
        self.schema
            .vertices
            .iter()
            .map(|v| v.shape.clone().expect("a type read from a shape"))
            .collect()
    }
}

/// The shapes of a document, read off it.
pub(crate) fn read(shapes: &[Shape], document: Document, syntax: Syntax, text: &str) -> Shapes {
    Shapes {
        schema: schema(shapes),
        document,
        syntax,
        text: text.to_owned(),
    }
}

/// The schema of `shapes`, in the order the module comment gives, each type with its shape.
fn schema(shapes: &[Shape]) -> Schema {
    let mut typed: Vec<&Shape> = shapes.iter().filter(|s| !s.id.starts_with("_:")).collect();
    typed.sort_by(|a, b| a.id.cmp(&b.id));
    typed.dedup_by(|a, b| a.id == b.id);
    let mut labels = Names::new(&[]);
    let label_of: Vec<String> = typed.iter().map(|s| labels.take(local(&s.id))).collect();
    let by_shape = |id: &str| typed.iter().position(|s| s.id == id);

    let mut schema = Schema::default();
    for (i, shape) in typed.iter().enumerate() {
        let mut names = Names::new(&[SUBJECT]);
        let mut edge_names = Names::new(&[]);
        let mut predicates = HashSet::new();
        let mut columns = Vec::new();
        let mut properties: Vec<_> = shape.properties.iter().collect();
        properties.sort_by(|a, b| a.predicate.cmp(&b.predicate));
        for Property {
            predicate,
            target,
            cardinality,
            min,
        } in properties
        {
            if !predicates.insert(predicate.clone()) {
                continue;
            }
            let destination = match target {
                Target::Shape(id) => by_shape(id),
                Target::Column(_) => None,
            };
            match (destination, target) {
                (Some(d), _) => schema.edges.push(EdgeType {
                    label: edge_names.take(local(predicate)),
                    source: label_of[i].clone(),
                    destination: label_of[d].clone(),
                    predicate: predicate.clone(),
                    min: *min,
                }),
                (None, Target::Column(object)) => columns.push(Column {
                    name: names.take(local(predicate)),
                    predicate: predicate.clone(),
                    object: object.clone(),
                    cardinality: *cardinality,
                    min: *min,
                }),
                // A shape no IRI names is no type: its values are IRIs.
                (None, Target::Shape(_)) => columns.push(Column {
                    name: names.take(local(predicate)),
                    predicate: predicate.clone(),
                    object: Object::Iri,
                    cardinality: *cardinality,
                    min: *min,
                }),
            }
        }
        schema.vertices.push(VertexType {
            label: label_of[i].clone(),
            class: shape.class.clone(),
            shape: Some(shape.id.clone()),
            columns,
        });
    }
    schema
}

/// A property shape whose maximum is 0 (SHACL `sh:maxCount 0`, ShEx `{0,0}`): it forbids the
/// predicate, and a property the shape forbids has no column.
pub(crate) fn forbidden(shape: &str, path: &str) -> Error {
    Error::Shapes(format!(
        "<{shape}>: the property <{path}> has a maximum of 0: a property the shape forbids has no column"
    ))
}

/// An IRI's local name, as a plain identifier.
fn local(iri: &str) -> String {
    let tail = iri
        .rsplit(['#', '/', ':'])
        .find(|s| !s.is_empty())
        .unwrap_or("x");
    let mut name: String = tail
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        name.insert(0, '_');
    }
    name
}

/// Names handed out once each.
struct Names(HashSet<String>);

impl Names {
    fn new(reserved: &[&str]) -> Self {
        Self(reserved.iter().map(|s| (*s).to_owned()).collect())
    }

    fn take(&mut self, name: String) -> String {
        let name = if name.starts_with("_graphAr") {
            format!("_{name}")
        } else {
            name
        };
        if self.0.insert(name.clone()) {
            return name;
        }
        (2..)
            .map(|n| format!("{name}_{n}"))
            .find(|n| self.0.insert(n.clone()))
            .expect("a free name")
    }
}
