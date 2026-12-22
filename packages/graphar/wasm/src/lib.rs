//! **`graphar-rdf`'s layout for JavaScript**: the module `@kanzo-tech/graphar/write` loads, and
//! nothing else. It reads a shape document and answers what a graph of it is made of — the files
//! that are not its data (`mapping.ttl`, the shape document, the information files) and the RDF
//! reading of each table — so the host's engine can write the tables with `COPY … TO` and the
//! layout stays [`graphar_rdf::layout`]'s, the one the Rust writer puts too.

use graphar_rdf::shapes::{Shapes, shacl, shex};
use graphar_rdf::{Cardinality, Object, RDF_LANG_STRING, Storage, layout as rdf_layout};
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

/// **The layout of the graph a shape document describes**: `syntax` is `shacl` (Turtle), `shexc`
/// or `shexj`, `name` the graph's (`<name>.graph.yml`), `chunk_size` the rows of each chunk.
///
/// Answers `{ files, vertices, edges }`:
///
/// - `files`: `[path, text]` pairs, in the order they are put, the graph document last — after
///   every table, so a reader that finds it finds everything it names;
/// - `vertices`: per vertex type, in the graph's order, `{ label, class?, blank, columns }`, each
///   column `{ name, predicate, object, storage, set, min }` — `object` is `iri`, `blank`,
///   `langString` or the literal's datatype IRI, `storage` the GraphAr data type that holds it;
/// - `edges`: per edge type, `{ label, source, destination, predicate, min }`.
///
/// # Errors
/// The shape document's refusal, and what [`graphar_rdf::layout`] refuses.
#[wasm_bindgen]
pub fn layout(syntax: &str, shapes: &str, name: &str, chunk_size: f64) -> Result<JsValue, JsError> {
    let shapes = document(syntax, shapes)?;
    let refused = |e: graphar_rdf::Error| JsError::new(&e.to_string());
    let layout = rdf_layout(&shapes, name, chunk_size as u64).map_err(refused)?;
    let schema = shapes.schema();
    let vertices: Vec<Value> = schema
        .vertices
        .iter()
        .map(|v| {
            let columns: Vec<Value> = v
                .columns
                .iter()
                .map(|c| {
                    json!({
                        "name": c.name,
                        "predicate": c.predicate,
                        "object": match &c.object {
                            Object::Iri => "iri",
                            Object::BlankNode => "blank",
                            Object::LangString(_) => RDF_LANG_STRING,
                            Object::Literal(datatype) => datatype.as_str(),
                        },
                        "lang": match &c.object {
                            Object::LangString(tag) => Some(tag.as_str()),
                            _ => None,
                        },
                        "storage": storage(c.storage()),
                        "set": c.cardinality == Cardinality::Set,
                        "min": c.min,
                    })
                })
                .collect();
            json!({
                "label": v.label,
                "class": v.class,
                "blank": v.blank,
                "columns": columns,
            })
        })
        .collect();
    let edges: Vec<Value> = schema
        .edges
        .iter()
        .map(|e| {
            json!({
                "label": e.label,
                "source": e.source,
                "destination": e.destination,
                "predicate": e.predicate,
                "min": e.min,
            })
        })
        .collect();
    let answer = json!({
        "files": layout.files,
        "vertices": vertices,
        "edges": edges,
    });
    js_sys::JSON::parse(&answer.to_string()).map_err(|_| JsError::new("the layout"))
}

/// The GraphAr data type of a storage, as an information file names it.
fn storage(storage: Storage) -> &'static str {
    match storage {
        Storage::String => "string",
        Storage::Int64 => "int64",
        Storage::Int32 => "int32",
        Storage::Bool => "bool",
        Storage::Date => "date",
        Storage::Timestamp => "timestamp",
        Storage::Double => "double",
        Storage::Float => "float",
    }
}

/// The shape document of `syntax`.
fn document(syntax: &str, text: &str) -> Result<Shapes, JsError> {
    let shapes = match syntax {
        "shacl" => shacl::from_turtle(text),
        "shexc" => shex::from_compact(text),
        "shexj" => shex::from_json(text),
        other => return Err(JsError::new(&format!("`{other}` is no shape syntax"))),
    };
    shapes.map_err(|e| JsError::new(&e.to_string()))
}
