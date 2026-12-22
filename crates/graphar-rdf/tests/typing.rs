//! The typing the writer assumes, on the running example of the paper: Don Quijote, Sancho and
//! their mounts. A node's type is the shape it validates against, as its producer states it in each
//! [`Subject`], and `rdf:type` is a predicate like any other; placing checks the structure of the
//! shape, and refuses a subject without what its shape requires.

use futures::TryStreamExt;
use futures::executor::block_on;
use graphar_rdf::shapes::{self, Shapes};
use graphar_rdf::{Error, Options, RDF_TYPE, Subject, write};

mod oracle;
use object_store::ObjectStore;
use object_store::{memory::InMemory, path::Path};
use oracle::read;
use oxrdf::Triple;
use oxttl::TurtleParser;
use std::collections::BTreeSet;

const PREFIXES: &str = "@prefix ex: <http://ex.org/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
";

/// The running example.
const QUIJOTE: &str = r#"
ex:quijote a ex:Character ; ex:name "Don Quijote"@es, "Don Quixote"@en ; ex:age 50 ; ex:rides ex:rocinante .
ex:sancho a ex:Character ; ex:name "Sancho Panza"@es, "Sancho Panza"@en ; ex:rides ex:rucio .
ex:rocinante a ex:Mount ; ex:name "Rocinante"@es ; ex:species "horse" .
ex:rucio a ex:Mount ; ex:name "Rucio"@es ; ex:species "donkey" .
"#;

/// Its shapes: each fixes its class.
const SHEX: &str = "PREFIX ex: <http://ex.org/>
PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
<http://ex.org/shapes/Character> CLOSED {
  a [ex:Character] ; ex:name [@en @es] + ; ex:age xsd:integer ? ;
  ex:rides @<http://ex.org/shapes/Mount> ?
}
<http://ex.org/shapes/Mount> CLOSED {
  a [ex:Mount] ; ex:name [@en @es] + ; ex:species xsd:string
}";

/// The same shapes in SHACL.
const SHACL: &str = "@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <http://ex.org/> .
@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
<http://ex.org/shapes/Character> a sh:NodeShape ; sh:closed true ;
  sh:property [ sh:path rdf:type ; sh:hasValue ex:Character ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:name ; sh:datatype rdf:langString ; sh:languageIn ( \"en\" \"es\" ) ; sh:minCount 1 ] ;
  sh:property [ sh:path ex:age ; sh:datatype xsd:integer ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:rides ; sh:node <http://ex.org/shapes/Mount> ; sh:maxCount 1 ] .
<http://ex.org/shapes/Mount> a sh:NodeShape ; sh:closed true ;
  sh:property [ sh:path rdf:type ; sh:hasValue ex:Mount ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:name ; sh:datatype rdf:langString ; sh:languageIn ( \"en\" \"es\" ) ; sh:minCount 1 ] ;
  sh:property [ sh:path ex:species ; sh:datatype xsd:string ; sh:minCount 1 ; sh:maxCount 1 ] .";

fn turtle(body: &str) -> Vec<Triple> {
    TurtleParser::new()
        .for_slice(format!("{PREFIXES}{body}").as_bytes())
        .collect::<Result<_, _>>()
        .expect("Turtle")
}

fn set(triples: impl IntoIterator<Item = Triple>) -> BTreeSet<String> {
    triples.into_iter().map(|t| t.to_string()).collect()
}

/// Writes `subjects` into a fresh store, and what it wrote or why not, with the files it left.
fn written(
    shapes: &Shapes,
    subjects: impl futures::Stream<Item = Result<Subject, Error>>,
) -> (InMemory, Result<graphar_rdf::Written, Error>) {
    let store = InMemory::new();
    let result = block_on(write(
        &store,
        &Path::from("g"),
        shapes,
        subjects,
        &Options::default(),
    ));
    (store, result)
}

fn listed(store: &InMemory) -> Vec<String> {
    block_on(store.list(None).try_collect::<Vec<_>>())
        .expect("a listing")
        .into_iter()
        .map(|m| m.location.to_string())
        .collect()
}

fn node(local: &str) -> String {
    format!("<http://ex.org/{local}>")
}

/// `triples` as one [`Subject`] per subject, each labelled `label` of `labels` by its subject's
/// local name: the assumed typing, as a producer that made each subject for a shape states it.
fn assumed(triples: Vec<Triple>, labels: &[(&str, &str)]) -> Vec<Result<Subject, Error>> {
    let label = |t: &Triple| {
        labels
            .iter()
            .find(|(s, _)| t.subject.to_string() == node(s))
            .map(|(_, l)| (*l).to_owned())
            .expect("a label")
    };
    let mut triples = triples;
    triples.sort_by_key(|t| t.subject.to_string());
    triples
        .chunk_by(|a, b| a.subject == b.subject)
        .map(|run| {
            Ok(Subject {
                label: label(&run[0]),
                triples: run.to_vec(),
            })
        })
        .collect()
}

const LABELS: [(&str, &str); 4] = [
    ("quijote", "Character"),
    ("sancho", "Character"),
    ("rocinante", "Mount"),
    ("rucio", "Mount"),
];

#[test]
fn an_assumed_subject_without_what_its_shape_requires_is_refused() {
    let ex = "http://ex.org/";
    for (name, shapes) in [
        ("ShEx", shapes::shex::from_compact(SHEX).expect("ShExC")),
        ("SHACL", shapes::shacl::from_turtle(SHACL).expect("SHACL")),
    ] {
        // The example as the producer types it writes.
        let (_, result) = written(
            &shapes,
            futures::stream::iter(assumed(turtle(QUIJOTE), &LABELS)),
        );
        result.unwrap_or_else(|e| panic!("{name}: {e}"));
        for (change, predicate) in [
            // A Character with no name: `ex:name [@en @es] +`, `sh:minCount 1`.
            (
                (
                    r#"ex:sancho a ex:Character ; ex:name "Sancho Panza"@es, "Sancho Panza"@en ;"#,
                    "ex:sancho a ex:Character ;",
                ),
                format!("{ex}name"),
            ),
            // A Mount with no species: ShEx's `min` is 1 unless said.
            ((r#"; ex:species "donkey" ."#, "."), format!("{ex}species")),
            // A Character without the class its shape fixes.
            (
                ("ex:quijote a ex:Character ;", "ex:quijote"),
                RDF_TYPE.to_owned(),
            ),
        ] {
            let triples = turtle(&QUIJOTE.replace(change.0, change.1));
            let (store, result) =
                written(&shapes, futures::stream::iter(assumed(triples, &LABELS)));
            let err = result.expect_err("refused");
            assert!(
                matches!(&err, Error::Missing { predicate: p, .. } if *p == predicate),
                "{name}, {predicate}: {err}"
            );
            assert!(
                !listed(&store).iter().any(|f| f.ends_with(".graph.yml")),
                "{name}: no graph document"
            );
        }
    }
}

#[test]
fn a_required_reference_is_a_minimum_of_its_edge_type() {
    let shapes = shapes::shex::from_compact(&SHEX.replace(
        "ex:rides @<http://ex.org/shapes/Mount> ?",
        "ex:rides @<http://ex.org/shapes/Mount> +",
    ))
    .expect("ShExC");
    let edge = &shapes.schema().edges[0];
    assert_eq!((edge.label.as_str(), edge.min), ("rides", 1));
    let triples = turtle(&QUIJOTE.replace(" ; ex:rides ex:rucio", ""));
    // Placing refuses it: sancho rides nothing.
    let (_, result) = written(
        &shapes,
        futures::stream::iter(assumed(triples.clone(), &LABELS)),
    );
    let err = result.expect_err("refused");
    assert!(
        matches!(&err, Error::Missing { subject, predicate, .. }
            if subject == "http://ex.org/sancho" && predicate == "http://ex.org/rides"),
        "{err}"
    );
}

#[test]
fn the_running_example_reads_back() {
    for (name, shapes) in [
        ("ShEx", shapes::shex::from_compact(SHEX).expect("ShExC")),
        ("SHACL", shapes::shacl::from_turtle(SHACL).expect("SHACL")),
    ] {
        let given = turtle(QUIJOTE);
        let (store, result) = written(
            &shapes,
            futures::stream::iter(assumed(given.clone(), &LABELS)),
        );
        let written = result.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            written.vertices,
            [("Character".to_owned(), 2), ("Mount".to_owned(), 2)]
        );
        assert_eq!(
            written.edges,
            [("Character_rides_Mount".to_owned(), 2)],
            "{name}"
        );
        let back = block_on(read(
            &store,
            &Path::from("g"),
            &written.info,
            shapes.schema(),
        ))
        .expect("read");
        assert_eq!(set(back), set(given), "{name}");
    }
}

#[test]
fn a_node_has_the_shape_its_producer_gives_whatever_its_class_says() {
    // No shape fixes a class: `rdf:type` is a column of IRIs like any other, and rocinante, which
    // claims to be a Character, is a Mount because its producer made it one.
    let shapes = shapes::shex::from_compact(
        "PREFIX ex: <http://ex.org/>
         PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
         PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
         <http://ex.org/shapes/Character> CLOSED {
           a IRI * ; ex:name [@en @es] + ; ex:age xsd:integer ? ;
           ex:rides @<http://ex.org/shapes/Mount> ?
         }
         <http://ex.org/shapes/Mount> CLOSED {
           a IRI * ; ex:name [@en @es] + ; ex:species xsd:string
         }",
    )
    .expect("ShExC");
    let given = turtle(&QUIJOTE.replace("ex:rocinante a ex:Mount", "ex:rocinante a ex:Character"));
    let (store, result) = written(
        &shapes,
        futures::stream::iter(assumed(given.clone(), &LABELS)),
    );
    let written = result.expect("written");
    assert_eq!(
        written.vertices,
        [("Character".to_owned(), 2), ("Mount".to_owned(), 2)]
    );
    let back = block_on(read(
        &store,
        &Path::from("g"),
        &written.info,
        shapes.schema(),
    ))
    .expect("read");
    // rocinante's `rdf:type ex:Character` is a value of Mount's `type` column, and reads back.
    assert_eq!(set(back), set(given));
}
