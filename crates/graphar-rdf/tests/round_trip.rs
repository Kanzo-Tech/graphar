//! Statement R: the triples the oracle (`oracle::read`) reads from a written graph are the triples
//! [`graphar_rdf::write`] was given, up to canonical lexical form, each subject typed as its producer
//! says (a map of each subject's type), in any order of subjects; and a graph that does not
//! conform, or a subject that comes twice, is refused, and no graph committed.

use std::collections::BTreeSet;

use futures::executor::block_on;
use std::collections::HashMap;

use graphar_rdf::shapes::Shapes;
use graphar_rdf::{Cardinality, Error, MAPPING_FILE, Object, Options, Subject, shapes, write};

mod oracle;
use object_store::ObjectStore;
use object_store::{memory::InMemory, path::Path};
use oracle::read;
use oxrdf::Triple;
use oxttl::{NTriplesParser, TurtleParser};

fn data(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR")))
        .expect("the data")
}

/// Parsed once: a parser labels each `[]` afresh.
fn people() -> Vec<Triple> {
    static PEOPLE: std::sync::LazyLock<Vec<Triple>> = std::sync::LazyLock::new(|| {
        TurtleParser::new()
            .for_slice(data("people.ttl").as_bytes())
            .collect::<Result<_, _>>()
            .expect("Turtle")
    });
    PEOPLE.clone()
}

fn set(triples: impl IntoIterator<Item = Triple>) -> BTreeSet<String> {
    triples.into_iter().map(|t| t.to_string()).collect()
}

/// `people.ttl` as it reads back: bob's age, height, `active` and `joined` in their canonical
/// forms, `joined` in UTC.
fn canonical() -> BTreeSet<String> {
    set(people())
        .into_iter()
        .map(|t| {
            t.replace(r#""031"^^"#, r#""31"^^"#)
                .replace(
                    r#""0"^^<http://www.w3.org/2001/XMLSchema#boolean>"#,
                    r#""false"^^<http://www.w3.org/2001/XMLSchema#boolean>"#,
                )
                .replace(r#""1.80"^^"#, r#""1.8E0"^^"#)
                .replace(
                    r#""2021-06-15T10:00:00.250+02:00"^^"#,
                    r#""2021-06-15T08:00:00.25Z"^^"#,
                )
        })
        .collect()
}

/// `triples` in the order given, a subject's run at a time, each run a [`Subject`] labelled as
/// `nodes` says, the producer's typing; a subject the map does not name has the label `""`, which no
/// type has.
fn subjects(
    nodes: &HashMap<String, String>,
    triples: Vec<Triple>,
) -> impl futures::Stream<Item = Result<Subject, Error>> + use<> {
    let mut runs: Vec<Subject> = Vec::new();
    for t in triples {
        match runs.last_mut() {
            Some(run) if run.triples[0].subject == t.subject => run.triples.push(t),
            _ => runs.push(Subject {
                label: nodes
                    .get(&t.subject.to_string()[1..].trim_end_matches('>').to_owned())
                    .cloned()
                    .unwrap_or_default(),
                triples: vec![t],
            }),
        }
    }
    futures::stream::iter(runs.into_iter().map(Ok))
}

/// `triples` grouped by subject, the subjects in order, each one's triples once each.
fn sorted(triples: Vec<Triple>) -> Vec<Triple> {
    let mut by_subject: std::collections::BTreeMap<String, BTreeSet<String>> = Default::default();
    let mut parsed: HashMap<String, Triple> = HashMap::new();
    for t in triples {
        let line = t.to_string();
        by_subject
            .entry(t.subject.to_string())
            .or_default()
            .insert(line.clone());
        parsed.insert(line, t);
    }
    by_subject
        .into_values()
        .flatten()
        .map(|line| parsed[&line].clone())
        .collect()
}

/// The type of each subject of `people.ttl`, as its producer would state it.
fn people_nodes() -> HashMap<String, String> {
    ["alice", "bob", "carol", "dave"]
        .map(|p| (format!("https://example.org/{p}"), "Person".to_owned()))
        .into_iter()
        .chain([(
            "https://example.org/acme".to_owned(),
            "Organization".to_owned(),
        )])
        .collect()
}

fn round_trip(
    shapes: &Shapes,
    nodes: &HashMap<String, String>,
    chunk_size: u64,
) -> (graphar_rdf::Written, BTreeSet<String>) {
    let store = InMemory::new();
    let root = Path::from("people");
    let options = Options {
        name: "people".to_owned(),
        chunk_size,
        ..Options::default()
    };
    let written = block_on(write(
        &store,
        &root,
        shapes,
        subjects(nodes, sorted(people())),
        &options,
    ))
    .unwrap_or_else(|e| panic!("written: {e}"));
    let back = block_on(read(&store, &root, &written.info, shapes.schema())).expect("read");
    let back_set = set(back.clone());
    assert_eq!(back.len(), back_set.len(), "no triple is read twice");
    (written, back_set)
}

#[test]
fn shacl_and_shex_make_one_schema() {
    let shacl = shapes::shacl::from_turtle(&data("people.shacl.ttl")).expect("SHACL");
    let shexj = shapes::shex::from_json(&data("people.shex.json")).expect("ShExJ");
    let shexc = shapes::shex::from_compact(&data("people.shex")).expect("ShExC");
    let (shacl, shexj, shexc) = (shacl.schema(), shexj.schema(), shexc.schema());
    // ShEx `max` defaults to 1, SHACL's to unbounded: the documents say the same, but for one
    // minimum. ShEx's `min` defaults to 1 as well, so `schema:name rdf:langString` requires an
    // Organization's name, where the SHACL document gives it no `sh:minCount`.
    assert_eq!(shexj, shexc);
    let name = |schema: &graphar_rdf::Schema| schema.vertices[0].columns[1].clone();
    assert_eq!(
        (
            name(shacl).predicate.as_str(),
            name(shacl).min,
            name(shexc).min
        ),
        ("https://schema.org/name", 0, 1)
    );
    let mut required = shacl.clone();
    required.vertices[0].columns[1].min = 1;
    assert_eq!(&required, shexc);
    // A type is a shape, named by it; the class it fixes is no column.
    assert_eq!(
        shacl
            .vertices
            .iter()
            .map(|v| (v.label.as_str(), v.class.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("Organization", Some("https://example.org/Organization")),
            ("Person", Some("https://example.org/Person")),
        ]
    );
    let person = shacl.vertex("Person").expect("Person");
    assert!(
        person
            .columns
            .iter()
            .all(|c| c.predicate != graphar_rdf::RDF_TYPE)
    );
    let names: Vec<(&str, &Object, Cardinality)> = person
        .columns
        .iter()
        .map(|c| (c.name.as_str(), &c.object, c.cardinality))
        .collect();
    let named = |predicate: &str| {
        let c = person.columns.iter().find(|c| c.predicate == predicate);
        c.map(|c| c.name.as_str())
    };
    // `http://xmlns.com/…` before `https://schema.org/…`: the first takes the name.
    assert_eq!(named("http://xmlns.com/foaf/0.1/name"), Some("name"));
    assert_eq!(named("https://schema.org/name"), Some("name_2"));
    // A column per language the shape lists, in the order of the tags.
    for (name, tag) in [("nick_en", "en"), ("nick_es", "es")] {
        assert!(
            names.iter().any(|(n, o, c)| *n == name
                && **o == Object::LangString(tag.into())
                && *c == Cardinality::Set),
            "{name}"
        );
    }
    let edges: Vec<String> = shacl
        .edges
        .iter()
        .map(graphar_rdf::EdgeType::triple)
        .collect();
    assert_eq!(
        edges,
        ["Person_knows_Person", "Person_worksFor_Organization"]
    );
}

#[test]
fn every_triple_comes_back_at_every_chunk_size_under_every_typing() {
    let shacl = shapes::shacl::from_turtle(&data("people.shacl.ttl")).expect("SHACL");
    let shex = shapes::shex::from_compact(&data("people.shex")).expect("ShExC");
    let nodes = people_nodes();
    let given = canonical();
    assert_ne!(given, set(people()), "the data has non-canonical forms");
    for (name, shapes) in [("SHACL", &shacl), ("ShEx", &shex)] {
        for chunk_size in [1, 2, 3, 1 << 20] {
            let (written, back) = round_trip(shapes, &nodes, chunk_size);
            let missing: Vec<_> = given.difference(&back).collect();
            let extra: Vec<_> = back.difference(&given).collect();
            assert!(
                missing.is_empty() && extra.is_empty(),
                "{name}, chunk {chunk_size}: missing {missing:#?}, extra {extra:#?}"
            );
            assert_eq!(written.triples as usize, given.len());
            assert_eq!(
                written.vertices,
                [("Organization".to_owned(), 1), ("Person".to_owned(), 4)]
            );
            // alice→bob, alice→carol, bob→alice, carol→dave.
            assert_eq!(written.edges[0], ("Person_knows_Person".to_owned(), 4));
            assert_eq!(
                written.edges[1],
                ("Person_worksFor_Organization".to_owned(), 2)
            );
        }
    }
}

/// A graph up to blank-node relabelling: its triples once its blank nodes are canonically labelled.
fn isomorphic(triples: impl IntoIterator<Item = Triple>) -> BTreeSet<String> {
    let mut graph: oxrdf::Graph = triples.into_iter().collect();
    graph.canonicalize(oxrdf::graph::CanonicalizationAlgorithm::Unstable);
    graph.iter().map(|t| t.to_string()).collect()
}

const BLANK_SHACL: &str = r#"
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix ex: <https://example.org/> .
@prefix shape: <https://example.org/shapes/> .
@prefix foaf: <http://xmlns.com/foaf/0.1/> .
@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
shape:Person a sh:NodeShape ;
  sh:property [ sh:path rdf:type ; sh:hasValue ex:Person ; sh:maxCount 1 ] ;
  sh:property [ sh:path foaf:name ; sh:datatype xsd:string ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:homepage ; sh:nodeKind sh:IRI ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:note ; sh:nodeKind sh:BlankNode ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:address ; sh:node shape:Address ; sh:maxCount 1 ] .
shape:Address a sh:NodeShape ; sh:nodeKind sh:BlankNode ;
  sh:property [ sh:path rdf:type ; sh:hasValue ex:Address ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:city ; sh:datatype xsd:string ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:resident ; sh:node shape:Person ] .
"#;

const BLANK_SHEX: &str = r#"
PREFIX ex: <https://example.org/>
PREFIX shape: <https://example.org/shapes/>
PREFIX foaf: <http://xmlns.com/foaf/0.1/>
PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
shape:Person { rdf:type [ex:Person] ; foaf:name xsd:string ? ; ex:homepage IRI ? ;
  ex:note BNODE ? ; ex:address @shape:Address ? }
shape:Address BNODE { rdf:type [ex:Address] ; ex:city xsd:string ? ; ex:resident @shape:Person * }
"#;

const BLANK_DATA: &str = r#"
@prefix ex: <https://example.org/> .
@prefix foaf: <http://xmlns.com/foaf/0.1/> .
ex:alice a ex:Person ; foaf:name "Alice" ; ex:homepage <https://alice.example> ;
  ex:note _:n ; ex:address _:a1 .
ex:bob a ex:Person ; ex:address _:a2 .
_:a1 a ex:Address ; ex:city "Oxford" ; ex:resident ex:alice, ex:bob .
_:a2 a ex:Address ; ex:resident ex:bob .
"#;

/// `triples` grouped by subject, each subject labelled with the local name of its `rdf:type`, as
/// the producer of the blank-node fixture states its typing.
fn typed(triples: Vec<Triple>) -> impl futures::Stream<Item = Result<Subject, Error>> + use<> {
    let mut runs: Vec<Subject> = Vec::new();
    for t in sorted(triples) {
        match runs.last_mut() {
            Some(run) if run.triples[0].subject == t.subject => run.triples.push(t),
            _ => runs.push(Subject {
                label: String::new(),
                triples: vec![t],
            }),
        }
    }
    for run in &mut runs {
        run.label = run
            .triples
            .iter()
            .find(|t| t.predicate.as_str() == "http://www.w3.org/1999/02/22-rdf-syntax-ns#type")
            .map(|t| t.object.to_string())
            .and_then(|c| {
                c.trim_end_matches('>')
                    .rsplit('/')
                    .next()
                    .map(str::to_owned)
            })
            .unwrap_or_default();
    }
    futures::stream::iter(runs.into_iter().map(Ok))
}

fn turtle(text: &str) -> Vec<Triple> {
    TurtleParser::new()
        .for_slice(text.as_bytes())
        .collect::<Result<_, _>>()
        .expect("Turtle")
}

/// **A shape of node kind blank node is a table of blank nodes**: its subjects, the edges to and
/// from it and a column of node kind blank node come back as blank nodes, beside IRIs, up to
/// isomorphism, and the mapping reads them as blank nodes.
#[test]
fn a_blank_node_shape_is_a_table_of_blank_nodes() {
    let given = turtle(BLANK_DATA);
    for shapes in [
        shapes::shacl::from_turtle(BLANK_SHACL).expect("SHACL"),
        shapes::shex::from_compact(BLANK_SHEX).expect("ShExC"),
    ] {
        let blank: Vec<_> = shapes.schema().vertices.iter().map(|v| v.blank).collect();
        assert_eq!(blank, [true, false], "Address, Person");
        for chunk_size in [1, 2, 1 << 20] {
            let store = InMemory::new();
            let root = Path::from("g");
            let options = Options {
                chunk_size,
                ..Options::default()
            };
            let written = block_on(write(
                &store,
                &root,
                &shapes,
                typed(given.clone()),
                &options,
            ))
            .unwrap_or_else(|e| panic!("written: {e}"));
            let back = block_on(read(&store, &root, &written.info, shapes.schema())).expect("read");
            assert_eq!(
                isomorphic(back),
                isomorphic(given.clone()),
                "chunk {chunk_size}"
            );
            let mapping =
                String::from_utf8(files(&store, "g").remove(MAPPING_FILE).expect("mapping"))
                    .expect("UTF-8");
            assert!(mapping.contains("BlankNode"), "{mapping}");
        }
    }
}

/// A subject or a value of the other node kind is refused, and so is a node kind that admits both.
#[test]
fn a_node_of_the_other_kind_is_refused() {
    let shapes = shapes::shacl::from_turtle(BLANK_SHACL).expect("SHACL");
    for (extra, expected) in [
        (
            "_:p a ex:Person .",
            "_:p is not a subject of Person, whose subjects are IRIs",
        ),
        (
            "ex:addr a ex:Address .",
            "<https://example.org/addr> is not a subject of Address, whose subjects are blank nodes",
        ),
        ("ex:bob ex:note ex:alice .", "not a value of Person.note"),
        ("ex:bob ex:homepage _:h .", "not a value of Person.homepage"),
    ] {
        let triples = turtle(&format!("{BLANK_DATA}\n{extra}"));
        let err = block_on(write(
            &InMemory::new(),
            &Path::from("g"),
            &shapes,
            typed(triples),
            &Options::default(),
        ))
        .expect_err(extra);
        assert!(
            matches!(&err, Error::Unplaced { reason, .. } if reason == expected),
            "{extra}: {err}"
        );
    }
    let both = BLANK_SHACL.replace(
        "sh:nodeKind sh:BlankNode ;",
        "sh:nodeKind sh:BlankNodeOrIRI ;",
    );
    let nonliteral = BLANK_SHEX.replace("ex:note BNODE", "ex:note NONLITERAL");
    for err in [
        shapes::shacl::from_turtle(&both).expect_err("a shape of both kinds"),
        shapes::shex::from_compact(&nonliteral).expect_err("a column of both kinds"),
    ] {
        assert!(err.to_string().contains("admits both"), "{err}");
    }
}

#[test]
fn rdf_type_is_a_predicate_like_any_other() {
    // No shape fixes the class: `rdf:type` is a set of IRIs, stored and read back.
    let shapes = shapes::shex::from_compact(
        "PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
         PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
         <https://example.org/shapes/Thing> { rdf:type IRI * ; <https://example.org/p> xsd:string ? }",
    )
    .expect("ShExC");
    let thing = &shapes.schema().vertices[0];
    assert_eq!(
        (thing.label.as_str(), thing.class.as_deref()),
        ("Thing", None)
    );
    assert_eq!(thing.columns[0].predicate, graphar_rdf::RDF_TYPE);
    let triples: Vec<Triple> = TurtleParser::new()
        .for_slice(
            b"@prefix ex: <https://example.org/> .
              ex:a a ex:A, ex:B ; ex:p \"x\" .
              ex:b ex:p \"y\" .",
        )
        .collect::<Result<_, _>>()
        .expect("Turtle");
    let store = InMemory::new();
    let root = Path::from("t");
    // No shape fixes a class, so the caller says each subject's type.
    let nodes: HashMap<String, String> = ["a", "b"]
        .map(|s| (format!("https://example.org/{s}"), "Thing".to_owned()))
        .into();
    let written = block_on(write(
        &store,
        &root,
        &shapes,
        subjects(&nodes, sorted(triples.clone())),
        &Options::default(),
    ))
    .expect("written");
    assert_eq!(written.vertices, [("Thing".to_owned(), 2)]);
    let back = block_on(read(&store, &root, &written.info, shapes.schema())).expect("read");
    assert_eq!(set(back), set(triples));
}

/// How a graph is refused: a subject typed no shape, or more than one, or a triple with no place.
#[derive(Debug, PartialEq)]
enum Refused {
    Typing(&'static str),
    Unplaced(&'static str),
}

#[test]
fn a_graph_that_does_not_conform_is_refused_and_nothing_written() {
    let shapes = shapes::shacl::from_turtle(&data("people.shacl.ttl")).expect("SHACL");
    let ex = "https://example.org/";
    let foaf = "http://xmlns.com/foaf/0.1/name";
    let xsd = "http://www.w3.org/2001/XMLSchema#";
    let rdf_type = graphar_rdf::RDF_TYPE;
    use Refused::{Typing as T, Unplaced as U};
    // The extra triple, and how it is refused when each subject's type is assumed from a map of
    // people.ttl's subjects: a subject the map does not name has no type, and placement refuses
    // every other triple with no place.
    for (extra, expected) in [
        (
            format!("<{ex}bob> <{rdf_type}> <{ex}Employee>"),
            U("Person has no column or edge of it"),
        ),
        (
            format!("<{ex}x> <{rdf_type}> <{ex}Thing>"),
            T("https://example.org/x"),
        ),
        (
            format!("<{ex}notyped> <{foaf}> \"Nobody\""),
            T("https://example.org/notyped"),
        ),
        (format!("_:x <{foaf}> \"Anonymous\""), T("_:x")),
        (
            format!("<{ex}carol> <{foaf}> \"Caroline\""),
            U("Person.name has at most one value"),
        ),
        (
            format!("<{ex}alice> <{ex}knows> <{ex}nobody>"),
            U("its object is not a row of Person"),
        ),
        (
            format!("<{ex}alice> <{ex}knows> _:b"),
            U("its object is not a row of Person"),
        ),
        (
            format!("<{ex}bob> <{ex}shoeSize> \"42.5\"^^<{xsd}decimal>"),
            U("Person has no column or edge of it"),
        ),
        (
            format!("<{ex}dave> <{ex}born> \"1985-13-01\"^^<{xsd}date>"),
            U("not a value of Person.born"),
        ),
        (
            format!("<{ex}acme> <{ex}founded> \"1999\"^^<{xsd}integer>"),
            U("not a value of Organization.founded"),
        ),
        // A language the shape does not list has no column, and no text without a tag either.
        (
            format!("<{ex}bob> <{ex}motto> \"Neugierig\"@de"),
            U("not a value of Person.motto_en"),
        ),
        (
            format!("<{ex}acme> <https://schema.org/name> \"ACME\"@fr"),
            U("not a value of Organization.name_en"),
        ),
        (
            format!("<{ex}bob> <{ex}nick> \"Bobby\""),
            U("not a value of Person.nick_en or Person.nick_es"),
        ),
    ] {
        let line = format!("{extra} .\n");
        let t: Triple = NTriplesParser::new()
            .for_slice(line.as_bytes())
            .next()
            .expect("a triple")
            .expect("N-Triples");
        let store = InMemory::new();
        let triples = people().into_iter().chain([t]);
        let err = block_on(write(
            &store,
            &Path::from("g"),
            &shapes,
            subjects(&people_nodes(), sorted(triples.collect())),
            &Options::default(),
        ))
        .expect_err(&extra);
        let got = match &err {
            Error::Unplaced { reason, .. } => U(Box::leak(reason.clone().into_boxed_str())),
            Error::Typing { subject, .. } => T(Box::leak(subject.clone().into_boxed_str())),
            other => panic!("{extra}: {other}"),
        };
        assert_eq!(got, expected, "{extra}: {err}");
        // No chunk of a million rows fills before the refusal, so nothing at all is written.
        let written: Vec<_> = block_on(futures::TryStreamExt::try_collect::<Vec<_>>(
            store.list(None),
        ))
        .expect("a listing");
        assert!(written.is_empty(), "{extra}: wrote {written:?}");
    }
}

#[test]
fn a_property_the_shape_forbids_is_refused() {
    let shacl = shapes::shacl::from_turtle(
        "@prefix sh: <http://www.w3.org/ns/shacl#> .
         @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
         <https://example.org/shapes/Thing> a sh:NodeShape ;
           sh:property [ sh:path <https://example.org/p> ; sh:datatype xsd:string ; sh:maxCount 0 ] .",
    );
    let shex = shapes::shex::from_compact(
        "PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
         <https://example.org/shapes/Thing> { <https://example.org/p> xsd:string {0,0} }",
    );
    for (name, refused) in [("SHACL", shacl), ("ShEx", shex)] {
        let Err(Error::Shapes(reason)) = refused else {
            panic!("{name}: a property with a maximum of 0 is refused");
        };
        assert!(
            reason.contains("<https://example.org/shapes/Thing>")
                && reason.contains("<https://example.org/p>")
                && reason.contains("has no column"),
            "{name}: {reason}"
        );
    }
}

/// A shape that admits language-tagged strings and lists no language is refused: the languages
/// are the columns, and only the shape can name them.
#[test]
fn a_tagged_property_with_no_language_is_refused() {
    let shacl = shapes::shacl::from_turtle(
        "@prefix sh: <http://www.w3.org/ns/shacl#> .
         @prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
         <https://example.org/shapes/Thing> a sh:NodeShape ;
           sh:property [ sh:path <https://example.org/p> ; sh:datatype rdf:langString ] .",
    );
    let shacl_empty = shapes::shacl::from_turtle(
        "@prefix sh: <http://www.w3.org/ns/shacl#> .
         <https://example.org/shapes/Thing> a sh:NodeShape ;
           sh:property [ sh:path <https://example.org/p> ; sh:languageIn () ] .",
    );
    let shex = shapes::shex::from_compact(
        "PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
         <https://example.org/shapes/Thing> { <https://example.org/p> rdf:langString * }",
    );
    let shex_json = shapes::shex::from_json(
        r#"{ "@context": "http://www.w3.org/ns/shex.jsonld", "type": "Schema", "shapes": [
             { "type": "ShapeDecl", "id": "https://example.org/shapes/Thing",
               "shapeExpr": { "type": "Shape", "expression": {
                 "type": "TripleConstraint", "predicate": "https://example.org/p",
                 "valueExpr": { "type": "NodeConstraint",
                   "datatype": "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString" } } } } ] }"#,
    );
    let shex_stem = shapes::shex::from_compact(
        "<https://example.org/shapes/Thing> { <https://example.org/p> [@en~] * }",
    );
    for (name, refused) in [
        ("ShExC language stem", shex_stem),
        ("SHACL sh:datatype", shacl),
        ("SHACL empty sh:languageIn", shacl_empty),
        ("ShExC", shex),
        ("ShExJ", shex_json),
    ] {
        let Err(Error::Shapes(reason)) = refused else {
            panic!("{name}: a tagged property with no language is refused");
        };
        assert!(
            reason.contains("<https://example.org/shapes/Thing>")
                && reason.contains("<https://example.org/p>")
                && reason.contains("lists no language"),
            "{name}: {reason}"
        );
    }
}

const TAGGED_SHACL: &str = r#"@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix ex: <https://example.org/> .
<https://example.org/shapes/Book> a sh:NodeShape ;
  sh:property [ sh:path ex:title ; sh:datatype rdf:langString ; sh:languageIn ( "es" "en" "en-GB" ) ; sh:minCount 1 ] ;
  sh:property [ sh:path ex:subtitle ; sh:languageIn ( "en" ) ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:published ; sh:datatype xsd:gYear ; sh:maxCount 1 ] ;
  sh:property [ sh:path ex:price ; sh:datatype xsd:decimal ; sh:maxCount 1 ] .
"#;

const TAGGED_SHEX: &str = "PREFIX ex: <https://example.org/>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
<https://example.org/shapes/Book> {
  ex:title [@en-GB @es @en] + ;
  ex:subtitle [@en] ? ;
  ex:published xsd:gYear ? ;
  ex:price xsd:decimal ?
}";

/// Lexical forms no canonical form would give back: each comes back as it was written.
const TAGGED_DATA: &str = r#"@prefix ex: <https://example.org/> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
ex:quijote ex:title "Don Quijote"@es, "Don Quixote"@en, "Don Quixote"@en-GB, "El ingenioso hidalgo"@es ;
  ex:subtitle "The ingenious gentleman"@en ; ex:published "1605"^^xsd:gYear ; ex:price "12.50"^^xsd:decimal .
ex:gilgamesh ex:title "Gilgamesh"@en ; ex:published "-2100"^^xsd:gYear .
ex:beowulf ex:title "Beowulf"@en ; ex:published "0999Z"^^xsd:gYear .
"#;

/// **Only GraphAr's own types.** A language-tagged string is a `string` column per language, its tag
/// the mapping's constant, and a year and a decimal are their lexical forms: the graph declares no
/// user-defined type, and every literal comes back exactly as it was written, tag and form.
#[test]
fn every_language_is_a_column_and_every_literal_comes_back_exactly() {
    let nodes: HashMap<String, String> = ["quijote", "gilgamesh", "beowulf"]
        .map(|s| (format!("https://example.org/{s}"), "Book".to_owned()))
        .into_iter()
        .collect();
    let given = turtle(TAGGED_DATA);
    for (name, shapes) in [
        (
            "SHACL",
            shapes::shacl::from_turtle(TAGGED_SHACL).expect("SHACL"),
        ),
        (
            "ShExC",
            shapes::shex::from_compact(TAGGED_SHEX).expect("ShExC"),
        ),
    ] {
        let book = shapes.schema().vertex("Book").expect("Book");
        let columns: Vec<(&str, &Object, Cardinality)> = book
            .columns
            .iter()
            .map(|c| (c.name.as_str(), &c.object, c.cardinality))
            .collect();
        let tag = |t: &str| Object::LangString(t.to_owned());
        let xsd = |t: &str| Object::Literal(format!("http://www.w3.org/2001/XMLSchema#{t}"));
        assert_eq!(
            columns,
            [
                ("price", &xsd("decimal"), Cardinality::Single),
                ("published", &xsd("gYear"), Cardinality::Single),
                ("subtitle_en", &tag("en"), Cardinality::Single),
                ("title_en", &tag("en"), Cardinality::Set),
                ("title_en_gb", &tag("en-gb"), Cardinality::Set),
                ("title_es", &tag("es"), Cardinality::Set),
            ],
            "{name}"
        );
        for chunk_size in [1, 2, 1 << 20] {
            let store = InMemory::new();
            let root = Path::from("g");
            let options = Options {
                chunk_size,
                ..Options::default()
            };
            let written = block_on(write(
                &store,
                &root,
                &shapes,
                subjects(&nodes, sorted(given.clone())),
                &options,
            ))
            .unwrap_or_else(|e| panic!("{name}, chunk {chunk_size}: {e}"));
            assert!(
                written.info.version.user_define_types.is_empty(),
                "{name}: {:?}",
                written.info.version
            );
            for v in &written.info.vertices {
                assert!(v.version.user_define_types.is_empty());
                for p in v.property_groups.iter().flat_map(|g| &g.properties) {
                    assert!(
                        !matches!(p.data_type, graphar_info::DataType::UserDefined(_)),
                        "{name}: {} is {:?}",
                        p.name,
                        p.data_type
                    );
                }
            }
            let back = block_on(read(&store, &root, &written.info, shapes.schema())).expect("read");
            let exact = |t: Vec<Triple>| t.iter().map(ToString::to_string).collect::<BTreeSet<_>>();
            assert_eq!(
                exact(back),
                exact(given.clone()),
                "{name}, chunk {chunk_size}"
            );
        }
    }
}

/// The files under `root`, by name, with their bytes.
fn files(store: &InMemory, root: &str) -> HashMap<String, Vec<u8>> {
    let listed: Vec<_> = block_on(futures::TryStreamExt::try_collect::<Vec<_>>(
        store.list(Some(&Path::from(root))),
    ))
    .expect("a listing");
    listed
        .into_iter()
        .map(|meta| {
            let bytes = block_on(async {
                object_store::ObjectStoreExt::get(store, &meta.location)
                    .await?
                    .bytes()
                    .await
            })
            .expect("the bytes");
            let name = meta.location.as_ref()[root.len() + 1..].to_owned();
            (name, bytes.to_vec())
        })
        .collect()
}

#[test]
fn the_shape_document_is_saved_as_it_was_read() {
    let shacl = data("people.shacl.ttl");
    let shexc = data("people.shex");
    let shexj = data("people.shex.json");
    let documents = [
        (
            shapes::shacl::from_turtle(&shacl).expect("SHACL"),
            &shacl,
            graphar_rdf::SHACL_FILE,
        ),
        (
            shapes::shex::from_compact(&shexc).expect("ShExC"),
            &shexc,
            graphar_rdf::SHEXC_FILE,
        ),
        (
            shapes::shex::from_json(&shexj).expect("ShExJ"),
            &shexj,
            graphar_rdf::SHEXJ_FILE,
        ),
    ];
    let all = [
        graphar_rdf::SHACL_FILE,
        graphar_rdf::SHEXC_FILE,
        graphar_rdf::SHEXJ_FILE,
    ];
    for (shapes, text, file) in &documents {
        assert_eq!(shapes.syntax().file(), *file);
        let store = InMemory::new();
        let written = block_on(write(
            &store,
            &Path::from("g"),
            shapes,
            subjects(&people_nodes(), sorted(people())),
            &Options::default(),
        ))
        .expect("written");
        let files = files(&store, "g");
        assert_eq!(
            files.get(*file).map(Vec::as_slice),
            Some(text.as_bytes()),
            "{file}"
        );
        assert!(
            all.iter()
                .filter(|f| *f != file)
                .all(|f| !files.contains_key(*f))
        );
        assert_eq!(
            written.info.extra_info,
            [
                (
                    graphar_rdf::MAPPING_KEY.to_owned(),
                    graphar_rdf::MAPPING_FILE.to_owned()
                ),
                (graphar_rdf::SHAPES_KEY.to_owned(), (*file).to_owned())
            ]
        );
        let graph = String::from_utf8(files["graph.graph.yml"].clone()).expect("UTF-8");
        assert!(graph.contains(file), "{graph}");
        // Each type's triples map says the shape its subjects conform to.
        let text = String::from_utf8(files[graphar_rdf::MAPPING_FILE].clone()).expect("UTF-8");
        let mapping = rml::rdf::parse_turtle(&text, None).expect("RML-Core");
        for shape in ["Person", "Organization"] {
            let map = oxrdf::NamedNode::new(format!("{}#{shape}", graphar_rdf::MAPPING_BASE))
                .expect("an IRI");
            let m = mapping
                .triples_maps
                .iter()
                .find(|m| m.id == rml::ast::Node::Iri(map.clone()))
                .unwrap_or_else(|| panic!("no <#{shape}> in {text}"));
            assert_eq!(
                m.logical_source.iterable,
                rml::ast::Iterable::Sql2008Table(format!("\"{shape}\""))
            );
            assert!(
                mapping.annotations.contains(&rml::ast::Annotation {
                    subject: map,
                    predicate: oxrdf::NamedNode::new_unchecked(graphar_rdf::DCT_CONFORMS_TO),
                    object: rml::ast::Constant::Iri(oxrdf::NamedNode::new_unchecked(format!(
                        "https://example.org/shapes/{shape}"
                    ))),
                }),
                "{text}"
            );
        }
    }
}

/// The triples of `subjects`, in that order, each subject's together.
fn by_subjects(triples: &[Triple], subjects: &[&str]) -> Vec<Triple> {
    subjects
        .iter()
        .flat_map(|s| {
            triples
                .iter()
                .filter(move |t| t.subject.to_string() == format!("<{s}>"))
                .cloned()
        })
        .collect()
}

/// Every file name under `root`.
fn names(store: &InMemory, root: &str) -> BTreeSet<String> {
    files(store, root).into_keys().collect()
}

fn by_node(persons: &[String], organizations: &[String]) -> HashMap<String, String> {
    persons
        .iter()
        .map(|p| (p.clone(), "Person".to_owned()))
        .chain(
            organizations
                .iter()
                .map(|o| (o.clone(), "Organization".to_owned())),
        )
        .collect()
}

#[test]
fn a_subject_that_reappears_is_refused_and_no_graph_is_committed() {
    let shapes = shapes::shacl::from_turtle(&data("people.shacl.ttl")).expect("SHACL");
    let ex = "https://example.org/";
    // alice's triples, then bob's, then alice's age again.
    let mut triples = by_subjects(&people(), &[&format!("{ex}alice"), &format!("{ex}bob")]);
    let again = triples[0].clone();
    assert_eq!(again.subject.to_string(), format!("<{ex}alice>"));
    triples.push(again);
    let store = InMemory::new();
    // A chunk a subject: alice's and bob's chunks are written before alice reappears.
    let options = Options {
        chunk_size: 1,
        ..Options::default()
    };
    let err = block_on(write(
        &store,
        &Path::from("g"),
        &shapes,
        subjects(&people_nodes(), triples),
        &options,
    ))
    .expect_err("alice twice");
    assert!(
        matches!(&err, Error::Ungrouped(s) if s == "https://example.org/alice"),
        "{err}"
    );
    assert!(
        err.to_string().contains("<https://example.org/alice>"),
        "{err}"
    );
    // What a streaming write had written is left — full chunks and the parts from them — and
    // nothing commits it: no type's count, no mapping, no information file.
    let left = names(&store, "g");
    assert!(
        left.iter()
            .all(|f| (f.starts_with("vertex/") || f.starts_with("edge/"))
                && !f.ends_with("vertex_count")),
        "{left:?}"
    );
    assert!(
        left.contains("vertex/Person/properties/chunk0"),
        "alice's chunk: {left:?}"
    );
}

#[test]
fn a_subject_has_its_own_triples_and_a_type_of_the_schema() {
    let shapes = shapes::shacl::from_turtle(&data("people.shacl.ttl")).expect("SHACL");
    let ex = "https://example.org/";
    let alice = by_subjects(&people(), &[&format!("{ex}alice")]);
    let bob = by_subjects(&people(), &[&format!("{ex}bob")]);
    let refused = |subject: Subject| {
        block_on(write(
            &InMemory::new(),
            &Path::from("g"),
            &shapes,
            futures::stream::iter([Ok(subject)]),
            &Options::default(),
        ))
        .expect_err("refused")
    };
    let err = refused(Subject {
        label: "Robot".to_owned(),
        triples: alice.clone(),
    });
    assert!(
        matches!(&err, Error::Typing { subject, types, .. }
            if subject == "https://example.org/alice" && types == &["Robot"]),
        "{err}"
    );
    assert!(err.to_string().contains("`Robot`"), "{err}");
    let err = refused(Subject {
        label: "Person".to_owned(),
        triples: alice.into_iter().chain(bob).collect(),
    });
    assert!(
        matches!(&err, Error::Unplaced { triple, reason }
            if triple.starts_with("<https://example.org/bob>")
                && reason.contains("<https://example.org/alice>")),
        "{err}"
    );
}

#[test]
fn an_edge_may_name_a_subject_before_or_after_it_in_every_order() {
    let shapes = shapes::shacl::from_turtle(&data("people.shacl.ttl")).expect("SHACL");
    let ex = |p: &str| format!("https://example.org/{p}");
    let persons: Vec<String> = ["alice", "bob", "carol", "dave"].map(ex).to_vec();
    let organizations = vec![ex("acme")];
    let nodes = by_node(&persons, &organizations);
    let given = canonical();
    let all: Vec<String> = persons.iter().chain(&organizations).cloned().collect();
    // Every order of the five subjects: every edge a forward reference in one, a backward one in
    // another, and every pair of rows in either order.
    let mut orders = vec![Vec::new()];
    for _ in 0..all.len() {
        orders = orders
            .into_iter()
            .flat_map(|o: Vec<&str>| {
                all.iter()
                    .filter(|s| !o.contains(&s.as_str()))
                    .map(|s| {
                        let mut o = o.clone();
                        o.push(s);
                        o
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    assert_eq!(orders.len(), 120);
    for order in &orders {
        let triples = by_subjects(&people(), order);
        {
            for chunk_size in [1, 2, 1 << 20] {
                let store = InMemory::new();
                let root = Path::from("g");
                let options = Options {
                    chunk_size,
                    ..Options::default()
                };
                let written = block_on(write(
                    &store,
                    &root,
                    &shapes,
                    subjects(&nodes, triples.clone()),
                    &options,
                ))
                .unwrap_or_else(|e| panic!("{order:?}, chunk {chunk_size}: {e}"));
                assert_eq!(written.triples as usize, given.len());
                assert_eq!(written.edges[0].1, 4);
                assert_eq!(written.edges[1].1, 2);
                let back =
                    block_on(read(&store, &root, &written.info, shapes.schema())).expect("read");
                assert_eq!(set(back), given, "{order:?}, chunk {chunk_size}");
            }
        }
    }

    // A forward reference that arrives as a subject of another type is refused when it arrives.
    let worksfor_bob: Triple = NTriplesParser::new()
        .for_slice(format!("<{}> <{}> <{}> .\n", ex("alice"), ex("worksFor"), ex("bob")).as_bytes())
        .next()
        .expect("a triple")
        .expect("N-Triples");
    let mut triples = by_subjects(&people(), &[&ex("dave"), &ex("carol")]);
    // alice works for bob, not for acme, and bob arrives after her.
    let alice: Vec<Triple> = by_subjects(&people(), &[&ex("alice")])
        .into_iter()
        .filter(|t| t.predicate.as_str() != ex("worksFor"))
        .chain([worksfor_bob])
        .collect();
    triples.extend(alice);
    triples.extend(by_subjects(&people(), &[&ex("bob"), &ex("acme")]));
    let err = block_on(write(
        &InMemory::new(),
        &Path::from("g"),
        &shapes,
        subjects(&nodes, triples),
        &Options::default(),
    ))
    .expect_err("bob is no organization");
    assert!(
        matches!(&err, Error::Unplaced { triple, reason }
            if triple.contains("worksFor") && reason == "its object is not a row of Organization"),
        "{err}"
    );
}

/// 7 people and 5 organizations, every person knowing two others and working for one: every type
/// more than three chunks of 2, and edges forward and backward in any order.
fn many() -> (Vec<Triple>, Vec<String>, Vec<String>) {
    let ex = "https://example.org/";
    let person = |i: usize| format!("{ex}p{i}");
    let organization = |i: usize| format!("{ex}o{i}");
    let mut text = String::new();
    for i in 0..7 {
        let p = person(i);
        text.push_str(&format!(
            "<{p}> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <{ex}Person> .
             <{p}> <http://xmlns.com/foaf/0.1/name> \"P{i}\" .
             <{p}> <{ex}age> \"{}\"^^<http://www.w3.org/2001/XMLSchema#integer> .
             <{p}> <{ex}nick> \"n{i}\"@en .
             <{p}> <{ex}knows> <{}> .
             <{p}> <{ex}knows> <{}> .
             <{p}> <{ex}worksFor> <{}> .\n",
            20 + i,
            person((i + 1) % 7),
            person((i + 3) % 7),
            organization(i % 5),
        ));
    }
    for i in 0..5 {
        text.push_str(&format!(
            "<{o}> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> <{ex}Organization> .
             <{o}> <{ex}founded> \"{}\"^^<http://www.w3.org/2001/XMLSchema#int> .\n",
            1990 + i,
            o = organization(i),
        ));
    }
    let triples = NTriplesParser::new()
        .for_slice(text.as_bytes())
        .collect::<Result<_, _>>()
        .expect("N-Triples");
    (
        triples,
        (0..7).map(person).collect(),
        (0..5).map(organization).collect(),
    )
}

#[test]
fn a_graph_of_many_chunks_under_every_type_streams_back() {
    let shapes = shapes::shacl::from_turtle(&data("people.shacl.ttl")).expect("SHACL");
    let (triples, persons, organizations) = many();
    let nodes = by_node(&persons, &organizations);
    // Interleaved, people from the last: p6 knows p0 and p2, which come later.
    let order: Vec<&str> = [6, 5, 4, 3, 2, 1, 0]
        .iter()
        .map(|&i| persons[i].as_str())
        .zip(organizations.iter().map(String::as_str).chain(["", ""]))
        .flat_map(|(p, o)| [p, o])
        .filter(|s| !s.is_empty())
        .collect();
    assert_eq!(order.len(), 12);
    let streamed = by_subjects(&triples, &order);
    assert_eq!(streamed.len(), triples.len());
    {
        let name = "by node";
        let store = InMemory::new();
        let root = Path::from("g");
        let options = Options {
            chunk_size: 2,
            ..Options::default()
        };
        let written = block_on(write(
            &store,
            &root,
            &shapes,
            subjects(&nodes, streamed.clone()),
            &options,
        ))
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            written.vertices,
            [("Organization".to_owned(), 5), ("Person".to_owned(), 7)],
            "{name}"
        );
        assert_eq!(
            written.edges,
            [
                ("Person_knows_Person".to_owned(), 14),
                ("Person_worksFor_Organization".to_owned(), 7)
            ],
            "{name}"
        );
        assert_eq!(written.triples as usize, triples.len());
        let files = names(&store, "g");
        for file in [
            "vertex/Person/properties/chunk3",
            "vertex/Organization/properties/chunk2",
            "edge/Person_knows_Person/ordered_by_source/adj_list/part3/chunk0",
            "edge/Person_knows_Person/ordered_by_source/offset/chunk3",
            "edge/Person_worksFor_Organization/ordered_by_source/edge_count3",
        ] {
            assert!(files.contains(file), "{name}: {file} in {files:?}");
        }
        assert!(!files.contains("vertex/Person/properties/chunk4"), "{name}");
        let back = block_on(read(&store, &root, &written.info, shapes.schema())).expect("read");
        assert_eq!(set(back), set(triples.clone()), "{name}");
    }
}

const SHARED_SHEX: &str = r#"
PREFIX ex: <https://example.org/>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
ex:Paper {
  ex:cites @ex:Paper * ; ex:cites @ex:Book * ;
  ex:by @ex:Person + ; ex:by xsd:string * ;
  ex:year xsd:integer ? ; ex:year xsd:string ?
}
ex:Book { ex:title xsd:string }
ex:Person { ex:name xsd:string }
"#;

const SHARED_DATA: &str = r#"
@prefix ex: <https://example.org/> .
ex:p1 ex:cites ex:p2, ex:b1 ; ex:by ex:a1, "Anonymous" ; ex:year 2001 .
ex:p2 ex:cites ex:p1, ex:b1 ; ex:by ex:a1 ; ex:year "circa 2001" .
ex:b1 ex:title "A book" .
ex:a1 ex:name "Ada" .
"#;

fn shared_nodes() -> HashMap<String, String> {
    [
        ("p1", "Paper"),
        ("p2", "Paper"),
        ("b1", "Book"),
        ("a1", "Person"),
    ]
    .map(|(s, t)| (format!("https://example.org/{s}"), t.to_owned()))
    .into_iter()
    .collect()
}

/// **One predicate may have several places in a type**: an edge type per destination type, a
/// column per datatype, and a column beside edge types. Every object comes back, whatever the order
/// of the subjects and however they fall in chunks: an edge whose destination arrives later waits
/// for it to say which edge type it is.
#[test]
fn one_predicate_reaches_every_type_and_datatype_it_names() {
    let shapes = shapes::shex::from_compact(SHARED_SHEX).expect("ShExC");
    let schema = shapes.schema();
    let paper = schema.vertex("Paper").expect("Paper");
    let columns: Vec<(&str, &Object)> = paper
        .columns
        .iter()
        .map(|c| (c.name.as_str(), &c.object))
        .collect();
    let xsd = |t: &str| Object::Literal(format!("http://www.w3.org/2001/XMLSchema#{t}"));
    assert_eq!(
        columns,
        [
            ("by", &xsd("string")),
            ("year", &xsd("integer")),
            ("year_2", &xsd("string")),
        ]
    );
    let edges: Vec<String> = schema.edges.iter().map(|e| e.triple()).collect();
    assert_eq!(
        edges,
        ["Paper_by_Person", "Paper_cites_Paper", "Paper_cites_Book"]
    );

    let given = turtle(SHARED_DATA);
    let nodes = shared_nodes();
    let all: Vec<String> = ["p1", "p2", "b1", "a1"]
        .map(|s| format!("https://example.org/{s}"))
        .to_vec();
    let mut orders = vec![Vec::new()];
    for _ in 0..all.len() {
        orders = orders
            .into_iter()
            .flat_map(|o: Vec<&str>| {
                all.iter()
                    .filter(|s| !o.contains(&s.as_str()))
                    .map(|s| {
                        let mut o = o.clone();
                        o.push(s);
                        o
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    for order in &orders {
        for chunk_size in [1, 2, 1 << 20] {
            let store = InMemory::new();
            let root = Path::from("g");
            let options = Options {
                chunk_size,
                ..Options::default()
            };
            let written = block_on(write(
                &store,
                &root,
                &shapes,
                subjects(&nodes, by_subjects(&given, order)),
                &options,
            ))
            .unwrap_or_else(|e| panic!("{order:?}, chunk {chunk_size}: {e}"));
            let counts: Vec<u64> = written.edges.iter().map(|e| e.1).collect();
            assert_eq!(counts, [2, 2, 2], "{order:?}, chunk {chunk_size}");
            let back = block_on(read(&store, &root, &written.info, schema)).expect("read");
            assert_eq!(
                set(back),
                set(given.clone()),
                "{order:?}, chunk {chunk_size}"
            );
        }
    }
}

/// An edge of several candidate types is checked once its destination says which: a forward
/// reference to a subject of none of them is refused, and so is a source with too few edges of a
/// type once its last such edge is placed.
#[test]
fn an_edge_of_several_types_is_checked_once_its_destination_arrives() {
    let shapes = shapes::shex::from_compact(SHARED_SHEX).expect("ShExC");
    let ex = |s: &str| format!("https://example.org/{s}");
    let write_all = |text: &str, order: &[&str]| {
        let given = turtle(text);
        let order: Vec<String> = order.iter().map(|s| ex(s)).collect();
        let order: Vec<&str> = order.iter().map(String::as_str).collect();
        block_on(write(
            &InMemory::new(),
            &Path::from("g"),
            &shapes,
            subjects(&shared_nodes(), by_subjects(&given, &order)),
            &Options::default(),
        ))
    };
    // p1 cites a1 before a1 arrives, and a1 is a Person: neither a Paper nor a Book.
    let err = write_all(
        r#"@prefix ex: <https://example.org/> .
        ex:p1 ex:cites ex:a1 ; ex:by ex:a1 .
        ex:a1 ex:name "Ada" ."#,
        &["p1", "a1"],
    )
    .expect_err("a Person is cited");
    assert!(
        matches!(&err, Error::Unplaced { triple, reason }
            if triple.contains("cites") && reason == "its object is not a row of Paper or Book"),
        "{err}"
    );
    // p1's one `ex:by` is a string: it has no Person, whatever else it waits for.
    let err = write_all(
        r#"@prefix ex: <https://example.org/> .
        ex:p1 ex:cites ex:b1 ; ex:by "Anonymous" .
        ex:b1 ex:title "A book" ."#,
        &["p1", "b1"],
    )
    .expect_err("no Person");
    assert!(
        matches!(&err, Error::Missing { predicate, .. } if predicate == &ex("by")),
        "{err}"
    );
}
