use super::*;

fn home() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tm-memory-{}", crate::secret::random_hex(6).unwrap()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn chat(id: &str, text: &str) -> Entry {
    Entry { kind: "chat".into(), source: id.into(), bot_id: "nova".into(), bot_name: "Nova".into(), title: "Talk".into(), at: 1_800_000_000, text: text.into(), said: Vec::new() }
}

fn ask(query: &str) -> Ask {
    Ask { query: query.into(), limit: 5, ..Default::default() }
}

fn until(what: &str, ok: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < end, "{what} did not happen");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn nothing_is_kept_until_the_person_says_where() {
    let dir = home();
    let m = Arc::new(LongMemory::at(dir.join("long-memory.json")));
    m.start(|| vec![chat("a", "The ferry leaves at nine")]);
    assert!(!m.is_on() && m.find(ask("ferry"), Duration::ZERO).is_err());
    assert!(m.for_task("when does the ferry leave", HashSet::new()).is_empty());
    assert!(m.set_up("/no/such/drive", 5).is_err() && m.set_up("relative", 5).is_err());

    let at = m.set_up(&dir.display().to_string(), 5).unwrap();
    assert_eq!(at, dir.canonicalize().unwrap().join(FOLDER));
    // What was in the chats already is there too.
    until("filling", || m.find(ask("ferry"), Duration::ZERO).unwrap().len() == 1);
    assert!(m.for_task("when does the ferry leave", HashSet::new()).contains("leaves at nine"));
    assert!(!m.for_task("when does the ferry leave", ["a".to_string()].into()).contains("nine"), "what the bot can already see is not said twice");
    // Another start finds it again.
    let again = LongMemory::at(dir.join("long-memory.json"));
    assert_eq!(again.find(ask("ferry"), Duration::ZERO).unwrap().len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn it_moves_whole_and_waits_for_a_drive_that_is_out() {
    let dir = home();
    let (one, two) = (dir.join("one"), dir.join("two"));
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    let m = Arc::new(LongMemory::at(dir.join("c.json")));
    m.start(|| vec![chat("a", "The ferry leaves at nine")]);
    m.set_up(&one.display().to_string(), 5).unwrap();
    until("filling", || !m.find(ask("ferry"), Duration::ZERO).unwrap().is_empty());
    m.set_up(&two.display().to_string(), 7).unwrap();
    assert!(!one.join(FOLDER).exists() && two.join(FOLDER).join(FILE).is_file());
    assert_eq!(m.find(ask("ferry"), Duration::ZERO).unwrap().len(), 1);

    std::fs::rename(&two, dir.join("pulled out")).unwrap();
    assert!(m.status()["away"].as_str().unwrap().contains("not connected"));
    assert!(!two.exists(), "an empty folder in the drive's place would start a second memory");
    std::fs::rename(dir.join("pulled out"), &two).unwrap();
    assert_eq!(m.find(ask("ferry"), Duration::ZERO).unwrap().len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_folder_is_read_followed_and_let_go() {
    let dir = home();
    let docs = dir.join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(docs.join("lease.md"), "The landlord is Mrs. Adeyemi").unwrap();
    let m = Arc::new(LongMemory::at(dir.join("c.json")));
    m.set_up(&dir.display().to_string(), 5).unwrap();
    let docs = m.add_folder(&docs.display().to_string()).unwrap();
    until("reading", || m.find(ask("landlord"), Duration::ZERO).unwrap().len() == 1);
    std::fs::remove_file(docs.join("lease.md")).unwrap();
    std::fs::write(docs.join("new.md"), "The landlord is Mr. Brandt").unwrap();
    m.wake();
    until("following", || m.find(ask("landlord"), Duration::ZERO).unwrap().iter().map(|h| h.title.as_str()).eq(["new.md"]));
    m.remove_folder(&docs.display().to_string()).unwrap();
    assert!(m.find(ask("landlord"), Duration::ZERO).unwrap().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_bot_gets_passages_with_their_source_or_is_told_there_is_nothing() {
    use tm_dictionary::Extension;
    let dir = home();
    let m = Arc::new(LongMemory::at(dir.join("c.json")));
    let grant = tm_dictionary::Grant { run: "comp-x".into(), page: "main".into(), unit: String::new() };
    let tools = LongMemoryTools::new(Arc::clone(&m), "now");
    let names = |t: &LongMemoryTools| t.tools(&grant).iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(names(&tools), ["long_memory_set_up"]);
    let refused = tools.call(&grant, "long_memory_set_up", &json!({ "place": dir })).await.unwrap().to_string();
    assert!(refused.contains("how much space"), "{refused}");
    tools.call(&grant, "long_memory_set_up", &json!({ "place": dir, "space_gb": 3 })).await.unwrap();
    assert_eq!(names(&tools).len(), 3);
    m.store().unwrap().keep(&chat("a", "Nova: The ferry leaves at nine")).unwrap();
    m.store().unwrap().keep(&chat("now", "Person: when does the ferry leave?")).unwrap();
    let said = tools.call(&grant, "long_memory_search", &json!({ "query": "ferry time" })).await.unwrap().to_string();
    assert!(said.contains("chat with Nova") && said.contains("January 2027") && said.contains("at nine") && !said.contains("when does"), "{said}");
    let none = tools.call(&grant, "long_memory_search", &json!({ "query": "submarine" })).await.unwrap().to_string();
    assert!(none.contains("do not guess"), "{none}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Facts hidden in thousands of real chats, and how many are found. `bench/memory/README.md` says how to run it.
#[test]
#[ignore = "needs the LongMemEval file and takes minutes the first time"]
fn bench_memory() {
    let at = PathBuf::from(std::env::var("TM_MEMORY_BENCH").expect("the folder with s.json"));
    let set: Vec<Value> = serde_json::from_slice(&std::fs::read(at.join("s.json")).unwrap()).unwrap();
    let store = Store::open(&at.join(FILE)).unwrap();
    let begun = Instant::now();
    if store.counts().unwrap().chats == 0 {
        for q in &set {
            for (id, turns) in q["haystack_session_ids"].as_array().unwrap().iter().zip(q["haystack_sessions"].as_array().unwrap()) {
                let text: String = turns.as_array().unwrap().iter().map(|t| format!("{}: {}\n\n", if t["role"] == "user" { "Person" } else { "Nova" }, t["content"].as_str().unwrap_or(""))).collect();
                let title = turns[0]["content"].as_str().unwrap_or("").chars().take(90).collect();
                let said = turns.as_array().unwrap().iter().filter(|t| t["role"] == "user").filter_map(|t| t["content"].as_str()).filter(|t| t.len() > 15).map(str::to_string).collect();
                store.keep(&Entry { title, text, said, ..chat(id.as_str().unwrap(), "") }).unwrap();
            }
        }
        println!("written in {:?}", begun.elapsed());
    }
    let begun = Instant::now();
    let mut n = 0;
    while read_some(&store).unwrap() {
        n += BATCH;
        if n % (BATCH * 200) == 0 {
            println!("read {n} in {:?}", begun.elapsed());
        }
    }
    println!("{:?}", store.counts().unwrap());
    let model = store.meta("model").expect("no model that reads for meaning");
    let everyone: HashSet<&str> = set.iter().flat_map(|q| q["haystack_session_ids"].as_array().unwrap()).filter_map(Value::as_str).filter(|id| !id.starts_with("sharegpt") && !id.starts_with("ultrachat")).collect();
    // Some chats are in the file twice, word for word, under two names. Either one is the right one.
    let same: HashMap<&str, String> = set
        .iter()
        .flat_map(|q| q["haystack_session_ids"].as_array().unwrap().iter().zip(q["haystack_sessions"].as_array().unwrap()))
        .map(|(id, s)| (id.as_str().unwrap(), s.as_array().unwrap().iter().filter_map(|t| t["content"].as_str()).collect()))
        .collect();
    let flat = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect::<Vec<char>>();
    for by_meaning in [false, true] {
        let (mut first, mut six, mut ten, mut all_ten, mut passage, mut count) = (0, 0, 0, 0, 0, 0);
        let mut took = Vec::new();
        let mut table: std::collections::BTreeMap<String, (u32, u32)> = Default::default();
        let (mut good, mut bad): (Vec<Hit>, Vec<Hit>) = Default::default();
        for q in &set {
            let query = q["question"].as_str().unwrap().to_string();
            let right: Vec<&str> = q["answer_session_ids"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            // Five hundred people are in the file, and "my dentist" is somebody else's for each. So: this
            // person's own chats, among all that belong to nobody.
            let own: HashSet<&str> = q["haystack_session_ids"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            let leave_out: HashSet<String> = everyone.difference(&own).map(|s| s.to_string()).collect();
            let t = Instant::now();
            let vector = by_meaning.then(|| meaning::of_question(&model, &query, Duration::from_secs(20)).unwrap());
            let hits = store.search(&Ask { query, vector, limit: 10, leave_out, ..Default::default() }).unwrap();
            took.push(t.elapsed());
            if q["question_id"].as_str().unwrap().ends_with("_abs") {
                bad.extend(hits.first().cloned());
                continue;
            }
            count += 1;
            // What a bot would be given, to count its tokens.
            if by_meaning {
                std::fs::write(at.join(format!("given-{count}.txt")), tools::written(&hits)).unwrap();
            }
            let place = hits.iter().position(|h| right.iter().any(|r| same[r] == same[h.source.as_str()]));
            first += u32::from(place == Some(0));
            six += u32::from(place.is_some_and(|n| n < 6));
            ten += u32::from(place.is_some());
            all_ten += u32::from(right.iter().all(|r| hits.iter().any(|h| same[h.source.as_str()] == same[r])));
            // Not only the right chat, but the very lines that answer.
            let lines: Vec<Vec<char>> = q["haystack_sessions"].as_array().unwrap().iter().flat_map(|s| s.as_array().unwrap()).filter(|t| t["has_answer"] == true).filter_map(|t| t["content"].as_str()).map(flat).collect();
            passage += u32::from(hits.iter().any(|h| {
                let text: String = flat(&h.text).into_iter().collect();
                lines.iter().any(|l| l.chunks(40).any(|c| c.len() == 40 && text.contains(&c.iter().collect::<String>())))
            }));
            let row = table.entry(q["question_type"].as_str().unwrap().into()).or_default();
            *row = (row.0 + u32::from(place.is_some()), row.1 + 1);
            good.extend(place.map(|n| hits[n].clone()));
        }
        took.sort();
        println!("meaning {by_meaning}: first {first}, in six {six}, in ten {ten}, all chats in ten {all_ten}, answering lines in ten {passage}, of {count}; median {:?}, slowest {:?}", took[took.len() / 2], took.last().unwrap());
        println!("  {table:?}");
        for (name, set) in [("right", &good), ("no answer exists", &bad)] {
            let share = |f: &dyn Fn(&Hit) -> bool| set.iter().filter(|h| f(h)).count() as f32 / set.len().max(1) as f32;
            println!("  {name}: sure {:.2}, words>=.6 {:.2}, meaning>=.5 {:.2} >=.55 {:.2}", share(&|h| h.sure), share(&|h| h.words >= 0.6), share(&|h| h.meaning >= 0.5), share(&|h| h.meaning >= 0.55));
        }
    }
}
