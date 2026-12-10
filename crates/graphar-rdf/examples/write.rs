//! Writes an RDF graph and its shapes as GraphAr to a directory:
//!
//! ```sh
//! cargo run -p graphar-rdf --example write -- <shapes.ttl | shapes.shex | shapes.shex.json> <data.ttl | data.nt> <labels> <dir> [chunk_size]
//! ```
//!
//! The writer assumes the producer's typing, and here the producer is `<labels>`: a line per
//! subject, its IRI and the label of its shape's vertex type, separated by whitespace. A graph that
//! does not conform to the shapes is refused, naming the subject or the triple and why.
//!
//! Beside the graph it writes `expected.nt`: the graph read back by the tests' oracle
//! (`tests/oracle`), one triple a line, sorted. It is the conformance fixture every other reader of
//! the graph is compared with — `@kanzo-tech/graphar`'s SQL, and the RML processors of
//! `conformance/rml` — and CI rewrites it with the graph and fails on a difference.

use std::collections::{BTreeMap, HashMap};

use futures::executor::block_on;
use graphar_rdf::{Options, Subject, shapes, write};
use object_store::{local::LocalFileSystem, path::Path};
use oxrdf::NamedOrBlankNode;
use oxttl::{NTriplesParser, TurtleParser};

#[path = "../tests/oracle/mod.rs"]
mod oracle;

/// The oracle's triples, beside the graph.
const EXPECTED_FILE: &str = "expected.nt";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [shapes_file, data, labels, dir, rest @ ..] = args.as_slice() else {
        return Err("usage: write <shapes> <data> <labels> <dir> [chunk_size]".into());
    };
    let shapes = match shapes_file.as_str() {
        f if f.ends_with(".json") => shapes::shex::from_json(&std::fs::read_to_string(f)?)?,
        f if f.ends_with(".shex") => shapes::shex::from_compact(&std::fs::read_to_string(f)?)?,
        f => shapes::shacl::from_turtle(&std::fs::read_to_string(f)?)?,
    };
    let labels: HashMap<String, String> = std::fs::read_to_string(labels)?
        .lines()
        .filter_map(|l| l.split_once(char::is_whitespace))
        .map(|(s, l)| (s.to_owned(), l.trim().to_owned()))
        .collect();
    let bytes = std::fs::read(data)?;
    let triples: Vec<oxrdf::Triple> = if data.ends_with(".nt") {
        NTriplesParser::new()
            .for_slice(&bytes)
            .collect::<Result<_, _>>()?
    } else {
        TurtleParser::new()
            .for_slice(&bytes)
            .collect::<Result<_, _>>()?
    };
    // Each subject's triples together, the subjects in IRI order, each labelled as `labels` says.
    let mut by_subject: BTreeMap<String, Vec<oxrdf::Triple>> = BTreeMap::new();
    for t in triples {
        let NamedOrBlankNode::NamedNode(s) = &t.subject else {
            return Err(format!("{t}: a blank-node subject").into());
        };
        by_subject.entry(s.as_str().to_owned()).or_default().push(t);
    }
    let subjects = by_subject
        .into_iter()
        .map(|(s, triples)| {
            let label = labels
                .get(&s)
                .cloned()
                .ok_or(format!("<{s}> has no label"))?;
            Ok::<_, String>(Subject { label, triples })
        })
        .collect::<Result<Vec<_>, _>>()?;
    std::fs::create_dir_all(dir)?;
    let store = LocalFileSystem::new_with_prefix(dir)?;
    let options = Options {
        chunk_size: rest
            .first()
            .map(|c| c.parse())
            .transpose()?
            .unwrap_or(1 << 20),
        ..Options::default()
    };
    let written = block_on(write(
        &store,
        &Path::from(""),
        &shapes,
        futures::stream::iter(subjects.into_iter().map(Ok)),
        &options,
    ))?;
    let back = block_on(oracle::read(
        &store,
        &Path::from(""),
        &written.info,
        shapes.schema(),
    ))?;
    let mut lines: Vec<String> = back.iter().map(|t| format!("{t} .\n")).collect();
    lines.sort();
    lines.dedup();
    std::fs::write(
        std::path::Path::new(dir).join(EXPECTED_FILE),
        lines.concat(),
    )?;
    println!(
        "{} triples: {:?}, {:?}",
        written.triples, written.vertices, written.edges
    );
    Ok(())
}
