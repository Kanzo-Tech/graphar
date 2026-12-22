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
//!   shape no IRI names), of blank nodes (`sh:nodeKind sh:BlankNode`, ShEx `BNODE`), or of
//!   literals of one datatype (`sh:datatype`);
//! - a column **per language** of language-tagged strings, the languages the shape lists
//!   (`sh:languageIn ("en" "es")`, ShEx `[@en @es]`), named `<predicate>_<tag>`: `label_en`,
//!   `label_es`. Each is a `string` column, and the mapping gives its values the tag. A property of
//!   `rdf:langString` that lists no language is refused, and so is a literal in a language its
//!   shape does not list, as any triple with no place is. The languages are known only from the
//!   shape, and a GraphAr column has one standard type: a column per language is the reading C++
//!   opens and no reader needs the mapping to split. What would reverse it is the type in
//!   [`crate::Object::LangString`]'s comment.
//!
//! A shape whose own node kind is blank node (`sh:nodeKind sh:BlankNode` on the node shape, ShEx
//! `BNODE` beside its shape) is a type of blank nodes, and every other a type of IRIs; an edge's end
//! is a node of its type. A node kind that admits both (`sh:BlankNodeOrIRI`, ShEx `NONLITERAL`), on
//! a shape or a property, is refused: a term map fixes its term type, so a table or a column holds
//! one or the other.
//!
//! A predicate stated more than once in a shape (ShEx `ex:p @<A> ; ex:p @<B>`, or `ex:p` both
//! a shape reference and a datatype) has a place for each: an edge type per destination, one label
//! for all of them, and a column per kind of object, named as the next paragraph but one says. What
//! [`crate::Schema::check`] cannot tell apart — a column of IRIs beside an edge type, two columns of
//! one datatype — is refused there; the same property stated twice is one place.
//!
//! It is single-valued when its maximum is 1 and a set otherwise, and its minimum (`sh:minCount`,
//! ShEx `min`, 1 unless said) is the fewest values [`crate::write()`] places for a node. A maximum
//! of 0 forbids the predicate, and the document is refused: a property the shape forbids has no
//! column. Anything else a shape says (`sh:or`, inverse and sequence paths, value ranges,
//! patterns) types nothing and is not checked by placing: a shape here only decides where a triple
//! goes, and [`crate::write()`] refuses a graph with a triple that has no place, which is the
//! closed reading (`sh:closed`, ShEx `CLOSED`) of these shapes. Checking all of it is a validator's,
//! which this crate does not run.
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

use std::collections::{HashMap, HashSet};

use crate::SUBJECT;
use crate::schema::{Cardinality, Column, EdgeType, Error, Object, Schema, VertexType};

/// What a property of a shape points at, before the shapes are matched to types.
#[derive(Clone, Debug)]
pub(crate) enum Target {
    /// A column of these objects.
    Column(Object),
    /// A column per language of language-tagged strings, the tags in lower case; none listed is
    /// refused by the decoder.
    Languages(Vec<String>),
    /// Values that validate against this shape.
    Shape(String),
}

/// A shape as both decoders read it.
#[derive(Clone, Debug)]
pub(crate) struct Shape {
    pub id: String,
    /// The one `rdf:type` the shape fixes.
    pub class: Option<String>,
    /// Whether its node kind is blank node.
    pub blank: bool,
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

/// A shape document: the [`Schema`] it describes, and the document as it was read, which
/// [`crate::write()`] saves beside the graph.
#[derive(Debug)]
pub struct Shapes {
    schema: Schema,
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
}

/// The shapes of a document, read off it.
pub(crate) fn read(shapes: &[Shape], syntax: Syntax, text: &str) -> Shapes {
    Shapes {
        schema: schema(shapes),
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
        // One edge label per predicate, whatever its destinations: GraphAr names an edge type
        // by `(src, edge, dst)`.
        let mut edge_labels: HashMap<&str, String> = HashMap::new();
        let mut columns: Vec<Column> = Vec::new();
        let mut properties: Vec<_> = shape.properties.iter().collect();
        properties.sort_by(|a, b| a.predicate.cmp(&b.predicate));
        for Property {
            predicate,
            target,
            cardinality,
            min,
        } in properties
        {
            let destination = match target {
                Target::Shape(id) => by_shape(id),
                Target::Column(_) | Target::Languages(_) => None,
            };
            match (destination, target) {
                (Some(d), _) => {
                    // The same property stated twice is one edge type.
                    if schema.edges.iter().any(|e| {
                        e.source == label_of[i]
                            && e.predicate == *predicate
                            && e.destination == label_of[d]
                    }) {
                        continue;
                    }
                    let label = edge_labels
                        .entry(predicate)
                        .or_insert_with(|| edge_names.take(local(predicate)))
                        .clone();
                    schema.edges.push(EdgeType {
                        label,
                        source: label_of[i].clone(),
                        destination: label_of[d].clone(),
                        predicate: predicate.clone(),
                        min: *min,
                    });
                }
                (None, target) => {
                    // A shape no IRI names is no type: its values are IRIs.
                    let objects: Vec<(Object, String)> = match target {
                        Target::Column(object) => vec![(object.clone(), local(predicate))],
                        Target::Shape(_) => vec![(Object::Iri, local(predicate))],
                        Target::Languages(tags) => {
                            let mut tags = tags.clone();
                            tags.sort();
                            tags.dedup();
                            tags.into_iter()
                                .map(|tag| {
                                    let name =
                                        format!("{}_{}", local(predicate), tag.replace('-', "_"));
                                    (Object::LangString(tag), name)
                                })
                                .collect()
                        }
                    };
                    for (object, name) in objects {
                        // The same property stated twice is one column.
                        if columns
                            .iter()
                            .any(|c| c.predicate == *predicate && c.object.kind() == object.kind())
                        {
                            continue;
                        }
                        columns.push(Column {
                            name: names.take(name),
                            predicate: predicate.clone(),
                            object,
                            cardinality: *cardinality,
                            min: *min,
                        });
                    }
                }
            }
        }
        schema.vertices.push(VertexType {
            label: label_of[i].clone(),
            class: shape.class.clone(),
            shape: Some(shape.id.clone()),
            blank: shape.blank,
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

/// A node kind that admits both IRIs and blank nodes, on a shape or one of its properties.
pub(crate) fn both(shape: &str, path: Option<&str>) -> Error {
    let at = path.map_or(String::new(), |p| format!(", the property <{p}>,"));
    Error::Shapes(format!(
        "<{shape}>{at} admits both IRIs and blank nodes: a table or a column holds one or the other"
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
