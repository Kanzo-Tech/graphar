//! The RDF reading of a GraphAr graph, as data: what each table, column and edge type means.

use std::collections::HashMap;

use arrow_schema::{DataType as Arrow, Field, Fields};
use graphar_info::{
    AdjListType, AdjacentList, DataType, EdgeInfo, FileType, GraphInfo, InfoVersion, Property,
    PropertyGroup, VertexInfo,
};
use graphar_parquet::UserTypes;

use crate::term::storage_of;
use crate::{RDF_LANG_STRING, SUBJECT};

/// The user-defined type of a language-tagged string: `gar/v1 (langString)`.
pub(crate) const LANG_STRING: &str = "langString";
/// The user-defined type of a year, `xsd:gYear`: `gar/v1 (year)`, an `int32`.
pub(crate) const YEAR: &str = "year";

/// The RDF reading of a GraphAr graph.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Schema {
    /// The vertex types, each a table of subjects.
    pub vertices: Vec<VertexType>,
    /// The edge types, each a predicate between the subjects of two vertex types.
    pub edges: Vec<EdgeType>,
}

/// A vertex type: a table whose rows are subjects, the `subject` column their IRIs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VertexType {
    /// The table's name, which is the GraphAr vertex type.
    pub label: String,
    /// The one class the type's shape fixes: every row has exactly that `rdf:type` triple, which
    /// the mapping writes as the triples map's class and no column stores. A type is not a class:
    /// its rows are the subjects of its type ([`crate::Subject`]).
    pub class: Option<String>,
    /// The IRI of the shape the type is, when the schema was read from shapes
    /// ([`crate::shapes`]): every row validates against it, and the mapping says so of the type's
    /// triples map (`dct:conformsTo`). `None` for a schema a host builds.
    pub shape: Option<String>,
    /// Whether its subjects are blank nodes, not IRIs: a shape whose node kind is blank node. A
    /// table holds one or the other, and `subject` holds the IRI or the blank node's label.
    pub blank: bool,
    /// The columns beside `subject`, in table order.
    pub columns: Vec<Column>,
}

/// A column of a vertex type: the objects of one predicate for each subject.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Column {
    /// The column's name, the GraphAr property.
    pub name: String,
    /// The predicate.
    pub predicate: String,
    /// What its objects are.
    pub object: Object,
    /// How many objects one subject has in it.
    pub cardinality: Cardinality,
    /// The fewest objects one subject has in it: SHACL `sh:minCount`, ShEx `min`. Placing a
    /// subject with fewer is refused ([`Error::Missing`]).
    pub min: u32,
}

/// What the objects of a column are.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Object {
    /// IRIs, as text.
    Iri,
    /// Blank nodes, as their labels.
    BlankNode,
    /// Language-tagged strings: `STRUCT<value, lang>`, GraphAr's user-defined `langString`.
    LangString,
    /// Literals of this datatype, stored as [`Storage`] says.
    Literal(String),
}

/// What tells the objects of one predicate apart, for [`Schema::check`]: a literal's datatype,
/// a tag, or the kind of node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ObjectKind<'a> {
    /// An IRI.
    Iri,
    /// A blank node.
    BlankNode,
    /// A language-tagged string.
    LangString,
    /// A literal of this datatype.
    Literal(&'a str),
}

impl Object {
    /// What its objects are, as [`ObjectKind`].
    #[must_use]
    pub fn kind(&self) -> ObjectKind<'_> {
        match self {
            Self::Iri => ObjectKind::Iri,
            Self::BlankNode => ObjectKind::BlankNode,
            Self::LangString => ObjectKind::LangString,
            Self::Literal(dt) if dt == RDF_LANG_STRING => ObjectKind::LangString,
            Self::Literal(dt) => ObjectKind::Literal(dt),
        }
    }
}

/// How many objects of a column one subject has.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cardinality {
    /// At most one: a value, or null.
    Single,
    /// Any number: a GraphAr `set`, a list of distinct values.
    Set,
}

/// An edge type: a predicate whose subject is a vertex of `source` and whose object a vertex of
/// `destination`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EdgeType {
    /// The GraphAr edge type.
    pub label: String,
    /// The source vertex type.
    pub source: String,
    /// The destination vertex type.
    pub destination: String,
    /// The predicate.
    pub predicate: String,
    /// The fewest edges of this type one source has, as [`Column::min`].
    pub min: u32,
}

/// The column type of a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Storage {
    /// `string`.
    String,
    /// `int64`.
    Int64,
    /// `int32`.
    Int32,
    /// `bool`.
    Bool,
    /// `date`.
    Date,
    /// `timestamp`.
    Timestamp,
    /// `double`.
    Double,
    /// `float`.
    Float,
    /// The user-defined `langString`.
    LangString,
    /// The user-defined `year`: an `xsd:gYear` as its year number, an `int32`.
    Year,
}

/// Why a schema is not one a graph can be written or read by.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// One IRI that would name two things in the RDF image (A2).
    #[error("`{iri}` names both `{first}` and `{second}`")]
    AmbiguousIri {
        /// The IRI.
        iri: String,
        /// The first thing it names.
        first: String,
        /// The second.
        second: String,
    },
    /// A name used twice, or reserved.
    #[error("`{0}` is used twice or is reserved")]
    Name(String),
    /// An edge type whose end is not a vertex type.
    #[error("edge `{0}` names a vertex type that does not exist")]
    End(String),
    /// A text that is not an IRI.
    #[error("`{0}` is not an IRI")]
    NotAnIri(String),
    /// A shape document that does not parse.
    #[error("the shapes: {0}")]
    Shapes(String),
    /// The triples do not parse, or their source failed: a caller ends the stream
    /// [`crate::write()`] reads with this, and the graph is not committed.
    #[error("the triples: {0}")]
    Syntax(String),
    /// A triple the schema has no place for: the graph does not conform to the closed reading of
    /// its shapes, and the graph is not committed ([`crate::write()`] says what is left).
    #[error("{triple} does not conform: {reason}")]
    Unplaced {
        /// The triple, in N-Triples.
        triple: String,
        /// Why it has no place.
        reason: String,
    },
    /// A subject whose triples are not together: it reappears after another subject's. The
    /// triples [`crate::write()`] takes are grouped by subject, and it checks that they are.
    #[error("<{0}> reappears after its triples ended: the triples are not grouped by subject")]
    Ungrouped(String),
    /// A subject with fewer values of a predicate than its type requires ([`Column::min`],
    /// [`EdgeType::min`], or the class its shape fixes): it does not conform to its shape, and the
    /// graph is not committed.
    #[error("<{subject}> does not conform: {reason}")]
    Missing {
        /// The subject.
        subject: String,
        /// The predicate it lacks values of.
        predicate: String,
        /// How many it has and how many its type requires.
        reason: String,
    },
    /// A subject typed with a label the schema does not have, by its [`crate::Subject`]. The graph
    /// is not committed.
    #[error("<{subject}> {}", typed(.types))]
    Typing {
        /// The subject.
        subject: String,
        /// The types it was given.
        types: Vec<String>,
    },
    /// Writing or reading the GraphAr files.
    #[error(transparent)]
    Parquet(#[from] graphar_parquet::Error),
    /// The mapping, refused by `rml`'s writer.
    #[error("the mapping: {0}")]
    Mapping(#[from] rml::Error),
    /// The information files.
    #[error(transparent)]
    Info(#[from] graphar_info::Error),
    /// Assembling a batch.
    #[error(transparent)]
    Arrow(#[from] arrow_schema::ArrowError),
    /// The store.
    #[error(transparent)]
    Store(#[from] object_store::Error),
    /// A table that does not hold what its information file says.
    #[error("{0}")]
    Invalid(String),
}

fn typed(types: &[String]) -> String {
    match types {
        [] => "has no type".to_owned(),
        [label] => format!("has the type `{label}`, which the schema does not have"),
        _ => format!("has more than one type: {}", types.join(", ")),
    }
}

impl Column {
    /// The column type that holds this column's objects.
    #[must_use]
    pub fn storage(&self) -> Storage {
        match &self.object {
            Object::Iri | Object::BlankNode => Storage::String,
            Object::LangString => Storage::LangString,
            Object::Literal(dt) if dt == RDF_LANG_STRING => Storage::LangString,
            Object::Literal(dt) => storage_of(dt),
        }
    }
}

impl Storage {
    /// The GraphAr data type.
    #[must_use]
    pub fn data_type(self) -> DataType {
        match self {
            Self::String => DataType::String,
            Self::Int64 => DataType::Int64,
            Self::Int32 => DataType::Int32,
            Self::Bool => DataType::Bool,
            Self::Date => DataType::Date,
            Self::Timestamp => DataType::Timestamp,
            Self::Double => DataType::Double,
            Self::Float => DataType::Float,
            Self::LangString => DataType::UserDefined(LANG_STRING.to_owned()),
            Self::Year => DataType::UserDefined(YEAR.to_owned()),
        }
    }

    /// The user-defined type it is, if it is one.
    #[must_use]
    pub fn user_defined(self) -> Option<&'static str> {
        match self {
            Self::LangString => Some(LANG_STRING),
            Self::Year => Some(YEAR),
            _ => None,
        }
    }
}

/// The Arrow type of `langString`: `STRUCT<value: STRING, lang: STRING>`.
#[must_use]
pub fn lang_string_type() -> Arrow {
    Arrow::Struct(Fields::from(vec![
        Field::new("value", Arrow::Utf8, false),
        Field::new("lang", Arrow::Utf8, false),
    ]))
}

/// The user-defined types a graph of this crate declares, with their Arrow types.
#[must_use]
pub fn user_types() -> UserTypes {
    UserTypes::from([
        (LANG_STRING.to_owned(), lang_string_type()),
        (YEAR.to_owned(), Arrow::Int32),
    ])
}

impl Schema {
    /// Whether the schema can be read unambiguously (A2): every object of a predicate has one
    /// place. A predicate may have several columns and edge types in one type, and its objects
    /// are told apart by what they are: a literal goes to the column of its datatype (one tagged
    /// column for language-tagged strings), an IRI or a blank node to the column of IRIs or blank
    /// nodes, else to the edge type of the type its node is a row of. So two columns of a type do
    /// not share a predicate and an [`ObjectKind`], and no edge type shares one with a column of
    /// its source: an IRI that names no row yet could be either. Edge types of one predicate from
    /// one type differ in their destinations, as GraphAr's `(src, edge, dst)` requires. Names are
    /// unique, none is reserved, and every IRI is one.
    ///
    /// What would reverse the column/edge rule: a writer that may hold a row until every IRI of
    /// it names a row or the input ends, which a streamed chunk cannot.
    ///
    /// # Errors
    /// The first thing that is not so.
    pub fn check(&self) -> Result<(), Error> {
        let ambiguous = |iri: &str, first: &str, second: &str| Error::AmbiguousIri {
            iri: iri.to_owned(),
            first: first.to_owned(),
            second: second.to_owned(),
        };
        let iri = |text: &str| -> Result<(), Error> {
            oxrdf::NamedNode::new(text)
                .map(|_| ())
                .map_err(|_| Error::NotAnIri(text.to_owned()))
        };
        let mut labels: HashMap<&str, ()> = HashMap::new();
        for v in &self.vertices {
            if !named(&v.label) || labels.insert(&v.label, ()).is_some() {
                return Err(Error::Name(v.label.clone()));
            }
            if let Some(class) = &v.class {
                iri(class)?;
            }
            if let Some(shape) = &v.shape {
                iri(shape)?;
            }
            let mut names: HashMap<&str, ()> = HashMap::new();
            let mut places: HashMap<(&str, ObjectKind), String> = HashMap::new();
            for c in &v.columns {
                if c.name == SUBJECT
                    || c.name.starts_with("_graphAr")
                    || !named(&c.name)
                    || names.insert(&c.name, ()).is_some()
                {
                    return Err(Error::Name(format!("{}.{}", v.label, c.name)));
                }
                iri(&c.predicate)?;
                if let Object::Literal(dt) = &c.object {
                    iri(dt)?;
                }
                let at = format!("{}.{}", v.label, c.name);
                if let Some(other) = places.insert((&c.predicate, c.object.kind()), at.clone()) {
                    return Err(ambiguous(&c.predicate, &other, &at));
                }
            }
            for e in self.edges.iter().filter(|e| e.source == v.label) {
                let blank = self.vertex(&e.destination).is_some_and(|d| d.blank);
                let kind = if blank {
                    ObjectKind::BlankNode
                } else {
                    ObjectKind::Iri
                };
                if let Some(other) = places.get(&(e.predicate.as_str(), kind)) {
                    return Err(ambiguous(&e.predicate, other, &e.triple()));
                }
            }
        }
        let mut triples: HashMap<String, ()> = HashMap::new();
        for e in &self.edges {
            iri(&e.predicate)?;
            if !named(&e.label) || triples.insert(e.triple(), ()).is_some() {
                return Err(Error::Name(e.triple()));
            }
            if !labels.contains_key(e.source.as_str())
                || !labels.contains_key(e.destination.as_str())
            {
                return Err(Error::End(e.triple()));
            }
        }
        Ok(())
    }

    /// The vertex type named `label`.
    #[must_use]
    pub fn vertex(&self, label: &str) -> Option<&VertexType> {
        self.vertices.iter().find(|v| v.label == label)
    }

    /// The information files of the graph [`crate::write()`] writes: a vertex type per
    /// [`VertexType`], an edge type per [`EdgeType`], each stored as one
    /// property group, and adjacency lists ordered by source, every chunk `chunk_size` rows.
    #[must_use]
    pub fn graph_info(&self, name: &str, chunk_size: u64) -> GraphInfo {
        // The user-defined types the columns use, in the order `Storage` names them.
        let mut used: Vec<&str> = self
            .vertices
            .iter()
            .flat_map(|v| &v.columns)
            .filter_map(|c| c.storage().user_defined())
            .collect();
        used.sort_by_key(|t| [LANG_STRING, YEAR].iter().position(|u| u == t));
        used.dedup();
        let version = InfoVersion {
            version: 1,
            user_define_types: used.into_iter().map(str::to_owned).collect(),
        };
        let property = |name: &str, data_type, primary: bool, nullable: bool, set: bool| Property {
            name: name.to_owned(),
            data_type,
            is_primary: primary,
            is_nullable: nullable,
            cardinality: if set {
                graphar_info::Cardinality::Set
            } else {
                graphar_info::Cardinality::Single
            },
        };
        let vertex = |label: &str, properties: Vec<Property>| VertexInfo {
            r#type: label.to_owned(),
            chunk_size,
            prefix: format!("vertex/{label}/"),
            labels: Vec::new(),
            property_groups: vec![PropertyGroup {
                properties,
                file_type: FileType::Parquet,
                prefix: "properties/".to_owned(),
            }],
            version: version.clone(),
        };
        let vertices: Vec<VertexInfo> = self
            .vertices
            .iter()
            .map(|v| {
                let mut properties = vec![property(SUBJECT, DataType::String, true, false, false)];
                properties.extend(v.columns.iter().map(|c| {
                    property(
                        &c.name,
                        c.storage().data_type(),
                        false,
                        true,
                        c.cardinality == Cardinality::Set,
                    )
                }));
                vertex(&v.label, properties)
            })
            .collect();
        let edges = self
            .edges
            .iter()
            .map(|e| EdgeInfo {
                src_type: e.source.clone(),
                edge_type: e.label.clone(),
                dst_type: e.destination.clone(),
                chunk_size,
                src_chunk_size: chunk_size,
                dst_chunk_size: chunk_size,
                directed: true,
                prefix: format!("edge/{}/", e.triple()),
                adj_lists: vec![AdjacentList {
                    r#type: AdjListType::OrderedBySource,
                    file_type: FileType::Parquet,
                    prefix: "ordered_by_source/".to_owned(),
                }],
                property_groups: Vec::new(),
                version: version.clone(),
            })
            .collect();
        GraphInfo {
            name: name.to_owned(),
            prefix: None,
            vertices,
            edges,
            labels: Vec::new(),
            version,
            extra_info: Vec::new(),
        }
    }
}

impl EdgeType {
    /// `<source>_<label>_<destination>`, GraphAr's name for the edge type and its table.
    #[must_use]
    pub fn triple(&self) -> String {
        format!("{}_{}_{}", self.source, self.label, self.destination)
    }
}

/// Whether a name can name a table, a column and a path segment: not empty, no `/`, no control
/// character. Any other is quoted wherever SQL reads it.
fn named(name: &str) -> bool {
    !name.is_empty() && !name.chars().any(|c| c == '/' || c.is_control())
}

/// Whether a name is a plain SQL identifier and a path segment: an ASCII letter or `_`, then
/// letters, digits and `_`.
pub(crate) fn plain(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}
