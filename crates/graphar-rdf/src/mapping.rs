//! A [`Plan`] as a mapping: the AST of `rml` (Kanzo-Tech/rml, crates.io `rml-rs`), which writes it
//! as RML-Core, `mapping.ttl`. graphar-rdf says what the tables mean; how a mapping is written is
//! `rml`'s.
//!
//! **RML-Core** (W3C KG-Construct Community Group, Draft Report, 16 March 2026), with RML-IO for
//! the logical sources: a triples map per [`Map`], over its table (`rml:SQL2008Table`) or its query
//! (`rml:SQL2008Query`). A table is `rml:iterator "\"Person\""`, a delimited SQL identifier, so
//! `Person` is not folded to `person` and `Order` is not a reserved word. A language-tagged
//! object's tag is its column's, a constant (`rml:language "en"`): the shape lists the languages,
//! so the mapping is a function of the schema alone, and written before the data.
//!
//! **A vertex type's triples map says which shape its subjects conform to**: `dct:conformsTo`
//! (DCMI Metadata Terms, "an established standard to which the described resource conforms"),
//! the shape's IRI, when the type was read from shapes. It generates no triple; it is the typing's
//! meaning, which the producer's typing guarantees of every row. That is the only triple outside
//! RML-Core: the mapping says how the tables become triples and nothing about labels,
//! which are the shapes' (`shapes.ttl`, …, beside it).
//!
//! **A triples map is named by the GraphAr names it reads** ([`Map::name`]): `<#Person>`,
//! `<#Person/nick>`, `<#Person_knows_Person>`, each name percent-encoded and `/` between them.
//!
//! The names are relative to [`MAPPING_BASE`], which the text declares: a name nothing dereferences, so
//! the mapping claims no location.
//!
//! **`rml:source` is an anonymous `rml:Source`.** The logical sources are table names a host binds
//! to the chunks when it opens the graph; a source that named a file would claim what the host
//! decides.

use ::rml::ast::{
    Annotation, Constant, Expression, Iterable, LanguageMap, LogicalSource, Mapping, Node,
    ObjectMap, PredicateObjectMap, SubjectMap, TermMap, TermType, TriplesMap,
};
use oxrdf::NamedNode;

use crate::DCT_CONFORMS_TO;
use crate::plan::{Expr, Map, Plan, Source, plan, quoted};
use crate::schema::{Error, Schema, plain};

/// What the triples maps' names are relative to, declared by the text (`@base`): a name nothing
/// dereferences (RFC 6761 `.invalid`), so `<#Person>` names the map and no location.
pub const MAPPING_BASE: &str = "https://graphar.invalid/mapping.ttl";

/// `mapping.ttl` for `schema`: the RML-Core text of its [`plan`].
///
/// # Errors
/// What [`Schema::check`] refuses, and what `rml` refuses to write.
pub fn mapping(schema: &Schema) -> Result<String, Error> {
    Ok(::rml::rdf::write_turtle(
        &rml(&plan(schema)?)?,
        Some(MAPPING_BASE),
    )?)
}

/// `plan` as an RML-Core mapping.
///
/// # Errors
/// A name or an IRI of the plan that is not one `rml` can hold.
pub fn rml(plan: &Plan) -> Result<Mapping, Error> {
    let mut mapping = Mapping::default();
    for m in &plan.maps {
        let source = match &m.source {
            Source::Table { .. } => Iterable::Sql2008Table(m.source.sql()),
            _ => Iterable::Sql2008Query(m.source.sql()),
        };
        mapping.triples_maps.push(triples_map(m, &m.name, source)?);
        conforms(&mut mapping, m, &m.name)?;
    }
    Ok(mapping)
}

/// The triples map of `m` named `name`, over `iterable`.
fn triples_map(m: &Map, name: &str, iterable: Iterable) -> Result<TriplesMap, Error> {
    let classes = m.classes.iter().map(|c| iri(c)).collect::<Result<_, _>>()?;
    let predicate_object_maps = m
        .objects
        .iter()
        .map(|(p, o)| {
            Ok(PredicateObjectMap {
                predicates: vec![TermMap::iri(iri(p)?)],
                objects: vec![ObjectMap::Term(term_map(o)?)],
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok(TriplesMap {
        id: Node::Iri(id(name)?),
        base_iri: None,
        logical_source: LogicalSource {
            source: None,
            iterable,
        },
        subject_map: SubjectMap {
            term: term_map(&m.subject)?,
            classes,
        },
        predicate_object_maps,
    })
}

/// `dct:conformsTo`, the shape of `m`, about its triples map `name`.
fn conforms(mapping: &mut Mapping, m: &Map, name: &str) -> Result<(), Error> {
    if let Some(shape) = &m.shape {
        mapping.annotations.push(Annotation {
            subject: id(name)?,
            predicate: NamedNode::new_unchecked(DCT_CONFORMS_TO),
            object: Constant::Iri(iri(shape)?),
        });
    }
    Ok(())
}

/// A term map reading the plan's attributes.
fn term_map(e: &Expr) -> Result<TermMap, Error> {
    let reading = |attribute: &str| TermMap {
        expression: Expression::Reference(reference(attribute)),
        term_type: None,
        datatype: None,
        language: None,
    };
    Ok(match e {
        Expr::Iri(a) => TermMap {
            term_type: Some(TermType::Iri),
            ..reading(a)
        },
        Expr::BlankNode(a) => TermMap {
            term_type: Some(TermType::BlankNode),
            ..reading(a)
        },
        Expr::Literal {
            attribute,
            datatype,
        } => TermMap {
            datatype: datatype.as_deref().map(iri).transpose()?,
            ..reading(attribute)
        },
        Expr::LangLiteral { attribute, lang } => TermMap {
            language: Some(LanguageMap::Constant(lang.clone())),
            ..reading(attribute)
        },
    })
}

fn iri(text: &str) -> Result<NamedNode, Error> {
    NamedNode::new(text).map_err(|_| Error::NotAnIri(text.to_owned()))
}

/// A triples map's IRI, a fragment of [`MAPPING_BASE`]: the name with every character outside unreserved
/// ones and `/` percent-encoded. A `/` separates the names of [`Map::name`], none of which holds
/// one (a fragment may: RFC 3986 §3.5).
fn id(name: &str) -> Result<NamedNode, Error> {
    use std::fmt::Write as _;
    let mut out = format!("{MAPPING_BASE}#");
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(char::from(b));
        } else {
            write!(out, "%{b:02X}").expect("a String");
        }
    }
    iri(&out)
}

/// An attribute as a reference: its name, delimited where it is not a plain identifier (RML-IO: a
/// reference to a relational source is a column name).
fn reference(name: &str) -> String {
    if plain(name) {
        name.to_owned()
    } else {
        quoted(name)
    }
}
