//! SHACL Core shapes graphs in Turtle (W3C Recommendation, 20 July 2017), read by rudof: its
//! `rudof_rdf` parses the Turtle and `shacl`'s `ShaclParser` turns the graph into shapes. This
//! module only reads the fragment the module comment of [`crate::shapes`] names off them.

use rudof_rdf::rdf_core::term::Object as Node;
use rudof_rdf::rdf_core::{RDFFormat, SHACLPath};
use rudof_rdf::rdf_impl::{OxigraphInMemory, ReaderMode};
use shacl::ast::{ASTComponent, ASTSchema, ASTShape};
use shacl::rdf::ShaclParser;
use shacl::types::{NodeKind, Value};

use super::{Property, Shape, Shapes, Syntax, Target};
use crate::schema::{Cardinality, Error, Object, untagged};
use crate::{RDF_LANG_STRING, RDF_TYPE};

/// The shapes of a SHACL shapes graph written in Turtle.
///
/// # Errors
/// [`Error::Shapes`] when the document does not parse or rudof refuses the shapes in it.
pub fn from_turtle(text: &str) -> Result<Shapes, Error> {
    let graph = OxigraphInMemory::from_str(text, &RDFFormat::Turtle, None, &ReaderMode::Strict)
        .map_err(|e| Error::Shapes(e.to_string()))?;
    let schema = ShaclParser::new(graph)
        .parse()
        .map_err(|e| Error::Shapes(e.to_string()))?;
    Ok(super::read(&shapes(&schema)?, Syntax::ShaclTurtle, text))
}

fn shapes(schema: &ASTSchema) -> Result<Vec<Shape>, Error> {
    schema
        .iter()
        .filter_map(|(id, shape)| match shape {
            ASTShape::NodeShape(node) => Some((id, node)),
            ASTShape::PropertyShape(_) => None,
        })
        .map(|(id, node)| {
            let kind = |k: NodeKind| node.components().contains(&ASTComponent::NodeKind(k));
            if kind(NodeKind::BNodeOrIri) {
                return Err(super::both(&label(id), None));
            }
            let blank = kind(NodeKind::BNode);
            let mut class = None;
            let mut properties = Vec::new();
            for p in node
                .property_shapes()
                .iter()
                .filter_map(|p| match schema.get_shape(p) {
                    Some(ASTShape::PropertyShape(p)) => Some(p),
                    _ => None,
                })
            {
                let SHACLPath::Predicate { pred } = p.path() else {
                    continue;
                };
                let components = p.components();
                let max = components.iter().find_map(|c| match c {
                    ASTComponent::MaxCount(n) => Some(*n),
                    _ => None,
                });
                if max == Some(0) {
                    return Err(super::forbidden(&label(id), pred.as_str()));
                }
                if components.contains(&ASTComponent::NodeKind(NodeKind::BNodeOrIri)) {
                    return Err(super::both(&label(id), Some(pred.as_str())));
                }
                if pred.as_str() == RDF_TYPE
                    && let Some(c) = fixed(components)
                {
                    class.get_or_insert(c);
                    continue;
                }
                let Some(target) = target(components) else {
                    continue;
                };
                if matches!(&target, Target::Languages(tags) if tags.is_empty()) {
                    return Err(untagged(&format!("<{}>", label(id)), pred.as_str()));
                }
                let cardinality = if max == Some(1) {
                    Cardinality::Single
                } else {
                    Cardinality::Set
                };
                let min = components
                    .iter()
                    .find_map(|c| match c {
                        ASTComponent::MinCount(n) => u32::try_from(*n).ok(),
                        _ => None,
                    })
                    .unwrap_or(0);
                properties.push(Property {
                    predicate: pred.as_str().to_owned(),
                    target,
                    cardinality,
                    min,
                });
            }
            Ok(Shape {
                id: label(id),
                class,
                blank,
                properties,
            })
        })
        .collect()
}

/// The one class a property shape on `rdf:type` fixes: `sh:hasValue c` with `sh:maxCount 1`, or
/// `sh:in (c)` with `sh:minCount 1` and `sh:maxCount 1` — exactly one value, and it is `c`.
fn fixed(components: &[ASTComponent]) -> Option<String> {
    let has = |wanted: &ASTComponent| components.contains(wanted);
    if !has(&ASTComponent::MaxCount(1)) {
        return None;
    }
    let iri = |v: &Value| match v {
        Value::Iri(i) => i.get_iri().ok().map(|i| i.as_str().to_owned()),
        Value::Literal(_) => None,
    };
    components.iter().find_map(|c| match c {
        ASTComponent::HasValue(v) => iri(v),
        ASTComponent::In(values) if values.len() == 1 && has(&ASTComponent::MinCount(1)) => {
            iri(&values[0])
        }
        _ => None,
    })
}

/// What a property shape's values are, by the first of `sh:datatype` (with the languages of
/// `sh:languageIn` for `rdf:langString`), `sh:languageIn`,
/// `sh:node`, a blank node by `sh:nodeKind sh:BlankNode`, and an IRI by `sh:class`,
/// `sh:nodeKind sh:IRI`, `sh:hasValue` or `sh:in` of IRIs it has. `sh:class` is not a reference:
/// it asks for a class triple, not a shape.
fn target(components: &[ASTComponent]) -> Option<Target> {
    let find = |f: fn(&ASTComponent) -> Option<Target>| components.iter().find_map(f);
    components
        .iter()
        .find_map(|c| match c {
            ASTComponent::Datatype(dt) => {
                let dt = dt.get_iri().ok()?;
                Some(if dt.as_str() == RDF_LANG_STRING {
                    Target::Languages(languages(components))
                } else {
                    Target::Column(Object::Literal(dt.as_str().to_owned()))
                })
            }
            _ => None,
        })
        .or_else(|| {
            components
                .iter()
                .any(|c| matches!(c, ASTComponent::LanguageIn(_)))
                .then(|| Target::Languages(languages(components)))
        })
        .or_else(|| {
            find(|c| match c {
                ASTComponent::Node(shape) => Some(Target::Shape(label(shape))),
                _ => None,
            })
        })
        .or_else(|| {
            find(|c| match c {
                ASTComponent::NodeKind(NodeKind::BNode) => Some(Target::Column(Object::BlankNode)),
                _ => None,
            })
        })
        .or_else(|| {
            find(|c| match c {
                ASTComponent::Class(Node::Iri(_)) | ASTComponent::NodeKind(NodeKind::Iri) => {
                    Some(Target::Column(Object::Iri))
                }
                ASTComponent::HasValue(Value::Iri(_)) => Some(Target::Column(Object::Iri)),
                ASTComponent::In(values)
                    if !values.is_empty() && values.iter().all(|v| matches!(v, Value::Iri(_))) =>
                {
                    Some(Target::Column(Object::Iri))
                }
                _ => None,
            })
        })
}

/// The languages `sh:languageIn` lists, in lower case; none when it is absent.
fn languages(components: &[ASTComponent]) -> Vec<String> {
    components
        .iter()
        .find_map(|c| match c {
            ASTComponent::LanguageIn(tags) => Some(
                tags.iter()
                    .map(|t| t.as_str().to_ascii_lowercase())
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default()
}

/// A shape's IRI, or a blank node's `_:label`.
fn label(id: &Node) -> String {
    match id {
        Node::Iri(iri) => iri.as_str().to_owned(),
        Node::BlankNode(b) => format!("_:{b}"),
        other => other.to_string(),
    }
}
