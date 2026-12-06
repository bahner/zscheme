use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use futures::{channel::oneshot, future::LocalBoxFuture};
use ma_zscheme::{
    eval_source, init_session_env, parse_dot_command, Ctx, DotOp, DotRegistry, InMemoryRegistry,
    SchemeCtx, SchemeErr, SchemeVal,
};

#[derive(Default)]
struct TestCtx {
    config: RefCell<InMemoryRegistry>,
    output: RefCell<String>,
    /// Requested byte counts, in call order. Tests assert on this to prove a
    /// host operation actually asked the CSPRNG seam for entropy.
    random_requests: RefCell<Vec<usize>>,
}

impl SchemeCtx for TestCtx {
    fn eval_dot(&self, command: &str) -> Result<SchemeVal, SchemeErr> {
        let (path, op) = parse_dot_command(command)
            .ok_or_else(|| SchemeErr::MaError(format!("bad dot command: {command}")))?;

        match op {
            DotOp::Get => {
                if let Some(value) = self.config.borrow().get(&path) {
                    Ok(SchemeVal::Str(value))
                } else {
                    let pairs = self.config.borrow().list(&path);
                    if pairs.is_empty() {
                        Err(SchemeErr::MaError(format!(
                            "no value at .{}",
                            path.replace('/', ".")
                        )))
                    } else {
                        Ok(SchemeVal::List(
                            pairs
                                .into_iter()
                                .map(|(key, _)| SchemeVal::Str(key))
                                .collect(),
                        ))
                    }
                }
            }
            DotOp::Set(value) => {
                self.config.borrow_mut().set(&path, &value);
                Ok(SchemeVal::Nil)
            }
            DotOp::Delete => {
                self.config.borrow_mut().delete_subtree(&path);
                Ok(SchemeVal::Nil)
            }
            DotOp::Meta { verb, args } => Err(SchemeErr::MaError(format!(
                "unsupported test dot meta: .{}!{} {}",
                path.replace('/', "."),
                verb,
                args
            ))),
        }
    }

    fn display_output(&self, text: &str) {
        self.output.borrow_mut().push_str(text);
    }

    fn random_bytes(&self, len: usize) -> Result<Vec<u8>, String> {
        let mut requests = self.random_requests.borrow_mut();
        requests.push(len);
        // A deterministic stand-in for the host CSPRNG: call N yields the
        // big-endian 8-byte value N, truncated to the requested length.
        let mut bytes = vec![0u8; len];
        let sequence = requests.len() as u64;
        let encoded = sequence.to_be_bytes();
        let take = encoded.len().min(len);
        bytes[len - take..].copy_from_slice(&encoded[encoded.len() - take..]);
        Ok(bytes)
    }

    fn resolve_target(&self, raw: &str) -> Result<String, String> {
        self.config.borrow().resolve_target(raw)
    }

    fn register_reply_sender(
        &self,
        _msg_id: String,
        _sender: oneshot::Sender<Result<SchemeVal, String>>,
    ) {
    }

    fn fetch_path<'a>(&'a self, path: &'a str) -> LocalBoxFuture<'a, Result<String, String>> {
        Box::pin(async move { Err(format!("no remote fetch in tests: {path}")) })
    }

    fn eval_actor<'a>(&'a self, cmd: &'a str) -> LocalBoxFuture<'a, Result<SchemeVal, SchemeErr>> {
        Box::pin(async move { Err(SchemeErr::MaError(format!("no actor RPC in tests: {cmd}"))) })
    }

    fn eval_actor_with_vals<'a>(
        &'a self,
        actor: &'a str,
        _args: &'a [SchemeVal],
    ) -> LocalBoxFuture<'a, Result<SchemeVal, SchemeErr>> {
        Box::pin(async move {
            Err(SchemeErr::MaError(format!(
                "no actor RPC in tests: {actor}"
            )))
        })
    }

    fn send_actor<'a>(
        &'a self,
        target: &'a str,
        verb: &'a str,
        _args: &'a [SchemeVal],
    ) -> LocalBoxFuture<'a, Result<String, String>> {
        Box::pin(async move { Err(format!("no RPC in tests: {target} {verb}")) })
    }

    fn send_text<'a>(
        &'a self,
        target: &'a str,
        _body: &'a str,
    ) -> LocalBoxFuture<'a, Result<String, String>> {
        Box::pin(async move { Err(format!("no inbox send in tests: {target}")) })
    }
}

fn eval(source: &str) -> Result<(SchemeVal, Rc<TestCtx>), SchemeErr> {
    init_session_env();
    let test_ctx = Rc::new(TestCtx::default());
    let ctx: Ctx = test_ctx.clone();
    let value = futures::executor::block_on(eval_source(source, ctx))?;
    Ok((value, test_ctx))
}

#[test]
fn production_events_render_humans_and_agents_as_occupants() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (event-look
                    (make-map "name" "Atrium" "description" "Quiet."
                              "children"
                              (list (make-map "actor" "did:ma:alice" "kind" "agent"
                                              "name" "Alice")
                                    (make-map "actor" "did:ma:world#attila" "kind" "agent"
                                              "name" "Attila"))
                              "exits" (make-map "mirror" "did:ma:world#mirror")))
                "#
    );

    let (_, ctx) = eval(&source).unwrap();
    assert_eq!(
        ctx.output.borrow().as_str(),
        "Atrium\nQuiet.\nOccupants:\nAlice\nAttila\nThis space appears to be empty.\nExits:\nmirror"
    );
}

#[test]
fn production_event_look_renders_every_published_trigger() {
    // Visibility is the room's decision alone: it never publishes `visible:
    // false` children in the first place. The client must not re-check the
    // `visible` prop — it renders exactly the children the room published.
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (event-look
                    (make-map "name" "Atrium" "description" "Quiet."
                              "children"
                              (list (make-map "actor" "did:ma:world#step" "kind" "trigger"
                                              "name" "staircase-trigger" "visible" "true")
                                    (make-map "actor" "did:ma:world#secret" "kind" "trigger"
                                              "name" "hidden-trigger" "visible" "false"))))
                "#
    );

    let (_, ctx) = eval(&source).unwrap();
    assert_eq!(
        ctx.output.borrow().as_str(),
        "Atrium\nQuiet.\nThis space appears to be empty.\nTriggers:\nstaircase-trigger\nhidden-trigger"
    );
}

#[test]
fn production_room_events_mutate_cached_children_and_snapshots_replace_them() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (define alice
                    (make-map "actor" "did:ma:alice" "kind" "agent" "name" "Alice"))
                (define lamp
                    (make-map "actor" "did:ma:world#lamp" "kind" "thing" "name" "Lamp"))
                (remember-room!
                    (make-map "actor" "did:ma:world#room" "name" "Room"
                              "children" (make-map "did:ma:alice" alice)))

                (on-event ":event" (list ":arrive" lamp))
                (on-event ":event" (list ":arrive" (map-set lamp "nick" "Brass Lamp")))
                (assert (= (length (room-child-pool last-room)) 2))
                (assert (equal?
                    (map-ref (find-entry-by-actor (room-child-pool last-room)
                                                  "did:ma:world#lamp")
                             "nick" "")
                    "Brass Lamp"))

                (on-event ":event" (list ":leave" lamp))
                (on-event ":event" (list ":leave" lamp))
                (assert (equal? (map entry-actor (room-child-pool last-room))
                                (list "did:ma:alice")))

                (remember-room!
                    (make-map "actor" "did:ma:world#room" "name" "Fresh"
                              "children" (make-map "did:ma:world#lamp" lamp)))
                (assert (equal? (map entry-actor (room-child-pool last-room))
                                (list "did:ma:world#lamp")))
                "room-event-cache-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "room-event-cache-ok");
}

#[test]
fn production_child_ctx_events_update_one_key_and_child_acks_replace_snapshot() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (define alice
                    (make-map "actor" "did:ma:alice" "kind" "agent" "name" "Alice"))
                (define lamp
                    (make-map "actor" "did:ma:world#lamp" "kind" "thing" "name" "Lamp" "nick" "Lamp"))
                (remember-room!
                    (make-map "actor" "did:ma:world#room" "kind" "room" "name" "Room"
                              "children" (make-map "did:ma:alice" alice
                                                   "did:ma:world#lamp" lamp)))

                ; A single child-ctx update refreshes exactly that child's key.
                (on-event ":event" (list ":child-ctx" (map-set lamp "nick" "Bag")))
                (assert (= (length (room-child-pool last-room)) 2))
                (assert (equal?
                    (map-ref (find-entry-by-actor (room-child-pool last-room)
                                                  "did:ma:world#lamp")
                             "nick" "")
                    "Bag"))
                (assert (equal?
                    (map-ref (find-entry-by-actor (room-child-pool last-room)
                                                  "did:ma:alice")
                             "name" "")
                    "Alice"))

                ; A room :child ack replaces the whole cached snapshot from the
                ; nested parent-ctx (e.g. after a roll-call rebuilds the list).
                (define rebuilt
                    (make-map "actor" "did:ma:world#room" "kind" "room" "name" "Fresh"
                              "children" (make-map "did:ma:world#lamp"
                                                   (map-set lamp "nick" "Bag"))))
                (on-event ":child"
                           (list (map-set (make-map "actor" "did:ma:me") "parent-ctx" rebuilt)))
                (assert (equal? (map entry-actor (room-child-pool last-room))
                                (list "did:ma:world#lamp")))
                (assert (equal? (map-ref last-room "name" "") "Fresh"))

                ; A :child whose ctx carries no room parent-ctx is ignored.
                (remember-room!
                    (make-map "actor" "did:ma:world#room" "kind" "room" "name" "Room"
                              "children" (make-map "did:ma:alice" alice
                                                   "did:ma:world#lamp" lamp)))
                (on-event ":child" (list (make-map "actor" "did:ma:world#lamp" "parent" "did:ma:me")))
                (assert (= (length (room-child-pool last-room)) 2))
                "child-ctx-events-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "child-ctx-events-ok");
}

#[test]
fn production_room_events_from_another_room_are_ignored_and_left() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.ctx.room: "did:ma:world#room")
                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (list ":ok"))
                (remember-room!
                    (make-map "actor" "did:ma:world#room" "kind" "room"
                              "name" "Room" "children" (make-map)))
                (define here
                    (make-map "actor" "did:ma:world#duckie" "kind" "agent"
                              "parent" "did:ma:world#room" "name" "Duckie"))
                (define elsewhere
                    (make-map "actor" "did:ma:world#ghost" "kind" "agent"
                              "parent" "did:ma:world#other" "name" "Ghost"))

                ; Another room's broadcasts are neither displayed nor cached, and
                ; that room is told once to forget us.
                (on-event ":event" (list ":arrive" elsewhere))
                (on-event ":event" (list ":say" elsewhere "boo"))
                (assert (equal? calls
                    (list (list "did:ma:world#other" "leave" ()))))
                (assert (= (length (room-child-pool last-room)) 0))

                ; The room we are actually in still narrates and caches normally.
                (on-event ":event" (list ":arrive" here))
                (assert (= (length (room-child-pool last-room)) 1))
                (on-event ":event" (list ":say" here "quack"))
                "foreign-room-events-ignored"
        "#
    );

    let (value, ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "foreign-room-events-ignored");
    assert_eq!(ctx.output.borrow().as_str(), "Duckie arrives.Duckie: quack");
}

#[test]
fn production_stale_room_child_broadcast_is_not_adopted() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.ctx.room: "did:ma:world#room")
                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (list ":ok"))
                (remember-room!
                    (make-map "actor" "did:ma:world#room" "kind" "room"
                              "name" "Room" "children" (make-map)))

                ; A stale room's whole-ctx :child ack must not replace the
                ; snapshot for the room we are in, and the stale room is left.
                (on-event ":child"
                          (list (make-map "actor" "did:ma:me"
                                          "parent" "did:ma:world#oldroom"
                                          "parent-ctx"
                                          (make-map "actor" "did:ma:world#oldroom"
                                                    "kind" "room"
                                                    "name" "Old"
                                                    "children" (make-map)))))
                (assert (equal? (map-ref last-room "name" "") "Room"))
                (assert (equal? calls
                    (list (list "did:ma:world#oldroom" "leave" ()))))
                "stale-child-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "stale-child-ok");
}

#[test]
fn production_event_name_skips_empty_attributes() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (assert (equal? (event-name (make-map "nick" "" "name" "Duckie"))
                                "Duckie"))
                (assert (equal? (event-name (make-map "nick" "" "name" ""
                                                       "actor" "did:ma:world#duckie"))
                                "did:ma:world#duckie"))
                (assert (equal? (event-name (make-map)) "(unknown)"))
                "event-name-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "event-name-ok");
}

#[test]
fn production_speech_events_take_a_context_and_text() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (define duckie
                    (make-map "actor" "did:ma:world#duckie" "name" "Duckie"))
                (on-event ":event" (list ":say" duckie "quack"))
                (on-event ":event" (list ":emote" duckie "dances"))
                "speech-events-ok"
        "#
    );

    let (value, ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "speech-events-ok");
    assert_eq!(ctx.output.borrow().as_str(), "Duckie: quackDuckie dances");
}

#[test]
fn production_event_handler_failures_propagate_instead_of_printing() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                ; A handler failure is an error, not narrative output: the host
                ; must receive it so it can render a red error line.
                (dispatch-event
                    (make-map ":boom" (lambda () (error "cable chewed")))
                    ":boom"
                    ())
        "#
    );

    let error = eval(&source).err().expect("handler failure must propagate");
    assert!(
        error.to_string().contains("cable chewed"),
        "unexpected error: {error}"
    );
}

#[test]
fn production_direct_speech_renders_verbatim_without_ctx() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                ; A bare :say/:emote carries only the words (no ctx), so it renders
                ; verbatim instead of crashing on a name lookup.
                (on-event ":say" (list "quack"))
                (on-event ":emote" (list "dances"))
                "direct-speech-ok"
        "#
    );

    let (value, ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "direct-speech-ok");
    assert_eq!(ctx.output.borrow().as_str(), "quackdances");
}

fn eval_file(path: &Path) -> Result<SchemeVal, SchemeErr> {
    let source = fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("failed to read functional test {}: {err}", path.display()));
    eval(&source).map(|(value, _)| value)
}

#[test]
fn unit_host_dot_parser_accepts_normalised_paths() {
    let (path, op) = parse_dot_command(".my.aliases.sky").unwrap();
    assert_eq!(path, "my/aliases/sky");
    assert!(matches!(op, DotOp::Get));

    let (path, op) = parse_dot_command(".my.i18n: nb").unwrap();
    assert_eq!(path, "my/i18n");
    assert!(matches!(op, DotOp::Set(value) if value == "nb"));
}

#[test]
fn unit_dot_parser_rejects_legacy_slash_local_config() {
    assert!(parse_dot_command("/my/aliases/sky").is_none());
    assert!(parse_dot_command("my/aliases/sky").is_none());
}

#[test]
fn unit_evaluator_reads_writes_and_deletes_dot_config() {
    let source = r#"
        (#.my.i18n: "nb")
        (assert (equal? (#.my.i18n) "nb"))
        (#.my.i18n:)
        (guard (e (#t "deleted")) (#.my.i18n))
    "#;

    let (value, _) = eval(source).unwrap();
    assert_eq!(value.display(), "deleted");
}

#[test]
fn unit_evaluator_rejects_hash_slash_my_config() {
    let error = match eval("(#/my/i18n)") {
        Ok((value, _)) => panic!("expected #/my config to fail, got {}", value.display()),
        Err(error) => error,
    };
    assert_ne!(error.to_string(), "");
}

#[test]
fn unit_evaluator_rejects_bare_dot_my_config() {
    let error = match eval("(.my.i18n)") {
        Ok((value, _)) => panic!("expected bare .my config to fail, got {}", value.display()),
        Err(error) => error,
    };
    assert_ne!(error.to_string(), "");
}

#[test]
fn unit_include_loads_from_dot_config_path() {
    let source = r#"
        (#.my.doc.lib: "(define (triple x) (* x 3))")
        (include #.my.doc.lib)
        (triple 14)
    "#;

    let (value, _) = eval(source).unwrap();
    assert_eq!(value.display(), "42");
}

#[test]
fn unit_stdlib_provides_list_accessors() {
    let stdlib = fs::read_to_string("lib/stdlib.zscheme").unwrap();
    let source = format!(
        r#"
        {stdlib}

        (assert (= (caar '((1 2) 3 4)) 1))
        (assert (equal? (cdar '((1 2) 3 4)) '(2)))
        (assert (= (cadr '(1 2 3 4)) 2))
        (assert (equal? (cddr '(1 2 3 4)) '(3 4)))
        (assert (= (caadr '(0 (1 2) 3)) 1))
        (assert (equal? (cdadr '(0 (1 2) 3)) '(2)))
        (assert (= (cadddr '(0 1 2 3 4)) 3))
        (assert (equal? (cddddr '(0 1 2 3 4 5)) '(4 5)))
        (assert (= (fib 10) 55))
        "list-accessors-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "list-accessors-ok");
}

#[test]
fn unit_stdlib_join_words_normalises_typed_literals() {
    // The terminal shorthand passes numbers and booleans as typed values;
    // join-words must render them as text instead of crashing string-append.
    let stdlib = fs::read_to_string("lib/stdlib.zscheme").unwrap();
    let source = format!(
        r#"
        {stdlib}

        (assert (equal? (join-words '("a" 5 2.5 #t #f)) "a 5 2.5 #t #f"))
        (assert (equal? (join-words '(())) ""))
        (assert (equal? (join-words '()) ""))
        "join-words-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "join-words-ok");
}

#[test]
fn production_runtime_resolves_ctx_references() {
    let stdlib = fs::read_to_string("lib/stdlib.zscheme").unwrap();
    let runtime = fs::read_to_string("lib/runtime.zscheme").unwrap();
    let source = format!(
        r#"
        {stdlib}
        {runtime}

        (define pool
          (list
            (make-map "actor" "did:ma:lamp" "name" "Brass Lamp"
                      "nick" "Light" "description" "A golden light")
            (make-map "did" "did:ma:desk" "name" "Writing Desk"
                      "nick" "Table" "description" "A wooden desk")
            (make-map "actor" "did:ma:lamp" "name" "Spare Lamp")))

        (assert (equal? (resolve-ref "brass" pool) '("did:ma:lamp")))
        (assert (equal? (resolve-ref "LIGHT" pool) '("did:ma:lamp")))
        (assert (equal? (resolve-ref "wooden" pool) '("did:ma:desk")))
        (assert (equal? (resolve-ref "desk" pool) '("did:ma:desk")))
        (assert (equal? (resolve-ref "lamp" pool) '("did:ma:lamp")))
        (assert (equal? (resolve-ref "missing" pool) '()))
        (assert (equal?
          (resolve-ref "shared"
            (list (make-map "actor" "did:ma:one" "name" "Shared one")
                  (make-map "actor" "did:ma:two" "name" "Shared two")))
          '("did:ma:one" "did:ma:two")))
        "runtime-resolver-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "runtime-resolver-ok");
}

#[test]
fn production_runtime_ok_predicates_distinguish_ack_from_reply() {
    let stdlib = fs::read_to_string("lib/stdlib.zscheme").unwrap();
    let runtime = fs::read_to_string("lib/runtime.zscheme").unwrap();
    let source = format!(
        r#"
        {stdlib}
        {runtime}

        ; ok? is the bare :ok ack only.
        (assert (ok? ":ok"))
        (assert (not (ok? (list ":ok" "prop updated"))))
        (assert (not (ok? "prop updated")))

        ; ok-reply? is the (:ok payload) tuple only.
        (assert (ok-reply? (list ":ok" "prop updated")))
        (assert (not (ok-reply? ":ok")))
        (assert (not (ok-reply? (list ":error" "nope"))))

        ; The payload is plain cdr.
        (assert (equal? (cdr (list ":ok" "prop updated")) (list "prop updated")))
        "ok-predicates-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "ok-predicates-ok");
}

#[test]
fn production_avatar_resolves_exactly_one_exit_actor() {
    let source = ["stdlib", "runtime", "avatar"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (set! last-room
                    (make-map "exits"
                        (make-map "hull" "did:ma:exit-hull")))
                (assert (equal? (resolve-exit "hull") "did:ma:exit-hull"))

                (set! last-room
                    (make-map "exits"
                        (make-map "east hatch" "did:ma:exit-one"
                                  "east door" "did:ma:exit-two")))
                (guard (error
                                ((string-contains error "matches more than one") "avatar-exit-resolver-ok")
                                (#t (error error)))
                    (resolve-exit "east"))
                "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "avatar-exit-resolver-ok");
}

#[test]
fn production_avatar_inventory_is_never_forged_by_a_view() {
    let source = ["stdlib", "runtime", "avatar"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.ctx.runtime: "did:ma:world")
                (define forge-target #f)
                (define (actor-call actor method . args)
                    (when (equal? method "forge")
                        (set! forge-target actor))
                    "did:ma:world#inventory")

                (assert (equal? (root) "did:ma:world#root"))
                ; a view never forges: with no inventory configured, none is
                ; created, and the pointer stays unset.
                (assert (equal? (my-inv-if-any) #f))
                (assert (equal? forge-target #f))

                (#.my.ctx.inv: "did:ma:elsewhere#travelling-bag")
                (set! forge-target #f)
                (assert (equal? (my-inv-if-any) "did:ma:elsewhere#travelling-bag"))
                (assert (equal? forge-target #f))
                "avatar-inventory-pure-view"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "avatar-inventory-pure-view");
}

const AVATAR_TEST_PREAMBLE: &str = r#"
                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.runtime: "did:ma:world")
                (#.my.ctx.room: "did:ma:world#room")
                (#.my.ctx.nick: "tester")
                (#.my.ctx.inv: "did:ma:world#inventory")

                (define lamp (make-map "actor" "did:ma:world#lamp" "kind" "thing"
                                       "parent" "did:ma:world#room" "name" "Brass Lamp"))
                (define box (make-map "actor" "did:ma:world#box" "kind" "container"
                                      "parent" "did:ma:world#room" "name" "Wooden Box"))
                (define coin (make-map "actor" "did:ma:world#coin" "kind" "thing"
                                       "parent" "did:ma:world#inventory" "name" "Silver Coin"))
                (define hull-exit
                    (make-map "actor" "did:ma:world#exit-hull" "kind" "passage"
                              "name" "hull" "nick" "hull"))
                (define room-snapshot
                    (make-map "actor" "did:ma:world#room" "parent" "did:ma:world#room"
                                        "nick" "tester" "name" "Test room" "description" "Ready."
                                        "children" (make-map "did:ma:world#lamp" lamp)
                                        "exits" (make-map "hull" "did:ma:world#exit-hull")))
                (set! last-room room-snapshot)

                (define actor-calls ())
                (define coin-confirmed #f)
                (define (actor-call actor method . args)
                    (assert (string? actor))
                    (assert (string? method))
                    (set! actor-calls (append actor-calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#coin")
                                (equal? method "child"))
                           (begin (set! coin-confirmed #t) ()))
                          ((and (equal? actor "did:ma:world#coin")
                                (equal? method "set-parent")
                                (not coin-confirmed))
                           (error "set-parent must be requested by current parent"))
                          ((equal? method "look") room-snapshot)
                                  ((and (equal? actor "did:ma:world#inventory")
                                      (equal? method "contents?")) (list coin box))
                                  ((and (equal? actor "did:ma:world#box")
                                      (equal? method "contents?")) (list coin))
                                  ((equal? method "contents?") ())
                                ((equal? method "traverse")
                                 (make-map "parent" "did:ma:world#room" "nick" "tester"))
                                ((equal? method "enter") room-snapshot)
                                ((equal? method "kind?") "/ma/container/0.0.1")
                                ((equal? method "owner?") "did:ma:owner")
                                ((equal? method "about") "Brass Lamp\nA test lamp.")
                                ((equal? method "who?") ())
                                ((equal? method "occupants?") ())
                                ((equal? method "things?") (list lamp box))
                                ((equal? method "exits?") (list hull-exit))
                                ((equal? method "help") "Actor help")
                                    ((and (equal? actor "did:ma:world#box")
                                        (equal? method "roll-call")
                                        (equal? (car args) "begin")) "roll-call begun")
                                ((equal? method "forge") "did:ma:world#new-thing")
                                ((equal? method "remove") "removed")
                                (else ())))

                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
"#;

const AVATAR_TEST_SMOKES: &str = r#"
                (smoke "go" (lambda () (go "hull")))
                (smoke "forge" (lambda () (forge "thing" "named" "Test Thing")))
                (smoke "enter" (lambda () (enter "did:ma:world#room" "tester")))
                (smoke "say" (lambda () (say "hello" "world")))
                (smoke "emote" (lambda () (emote "waves")))
                (smoke "claim" (lambda () (claim "lamp")))
                (smoke "tell" (lambda () (tell "lamp" "to" "ping" "once")))
                (smoke "equip" (lambda () (equip "did:ma:world#box")))
                (smoke "inv show" (lambda () (inv)))
                (smoke "look" (lambda () (look)))
                (smoke "look target" (lambda () (look "lamp")))
                "avatar-commands-ok"
"#;

fn avatar_command_test_source() -> String {
    let libs = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    format!("{libs}\n{AVATAR_TEST_PREAMBLE}\n{AVATAR_TEST_SMOKES}")
}

#[test]
fn production_avatar_commands_accept_representative_arguments() {
    let (value, _) = eval(&avatar_command_test_source()).unwrap();
    assert_eq!(value.display(), "avatar-commands-ok");
}

/// The avatar owns the human `dig` grammar: it forwards `to`/`back`/`with`
/// unchanged to the room, and treats a passage DID-URL in the first slot as the
/// local rename form rather than a new direction. The rename name is the whole
/// remainder, so it needs no quoting even though it contains `with`.
#[test]
fn production_avatar_dig_forwards_back_and_rename_forms() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.ctx.room: "did:ma:world#room")
                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (list ":ok" ()))

                (dig "down" "to" "Top of a very large tree" "back" "up")
                (dig "did:ma:world#passage-1" "up")
                (dig "did:ma:world#passage-1" "column" "with" "winding" "steps")

                (assert (equal? (list-ref calls 0)
                                (list "did:ma:world#room" "dig"
                                      (list "down" "to" "Top of a very large tree" "back" "up"))))
                (assert (equal? (list-ref calls 1)
                                (list "did:ma:world#room" "dig"
                                      (list "did:ma:world#passage-1" "up"))))
                ;; A rename names this room's local exit cosmetically, so every
                ;; remaining word joins the name — `with` is not a separator here.
                (assert (equal? (list-ref calls 2)
                                (list "did:ma:world#room" "dig"
                                      (list "did:ma:world#passage-1"
                                            "column with winding steps"))))
                ;; A rename with no name is a usage error, never an empty exit name.
                (assert (guard (e (#t (string-contains e "usage: dig")))
                    (dig "did:ma:world#passage-1")
                    #f))
                "avatar-dig-grammar"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "avatar-dig-grammar");
}

/// A successful dig ack may arrive as `Nil`, the `:ok` atom, or a flattened
/// `(:ok text)` payload depending on the host, and none of them is an actor
/// error. Only a real `(:error reason)` reply may raise.
#[test]
fn production_avatar_dig_accepts_host_flattened_replies() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (show-dig-reply nil)
                (show-dig-reply ":ok")
                (show-dig-reply "Exit up -> did:ma:world#passage-1")
                (show-dig-reply (list ":ok"))
                (show-dig-reply (list ":ok" "Exit down -> did:ma:world#passage-2"))
                (assert (guard (e (#t (string-contains e "not authorised")))
                    (show-dig-reply (list ":error" "not authorised"))
                    #f))
                "dig-replies-ok"
        "#
    );

    let (value, ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "dig-replies-ok");
    assert_eq!(
        ctx.output.borrow().as_str(),
        "Exit up -> did:ma:world#passage-1Exit down -> did:ma:world#passage-2"
    );
}

#[test]
fn production_avatar_enter_leaves_previous_room() {
    // A move into a different room ends presence in the previous one: the
    // avatar must tell the old room it left, or the room keeps a stale child
    // (its trigger never counts the departure, and a later return broadcasts
    // no :arrive either — it is an "unchanged re-entry").
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.runtime: "did:ma:world")
                (#.my.ctx.room: "did:ma:world#room")
                (#.my.ctx.nick: "tester")
                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((equal? method "enter")
                           (make-map "parent" "did:ma:world#room-b" "nick" "tester"))
                          (else ())))

                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))

                (smoke "enter" (lambda () (enter "did:ma:world#room-b" "tester")))
                ; The move completed and the previous room was told to :leave.
                (assert (equal? (#.my.ctx.room) "did:ma:world#room-b"))
                (assert (member? (list "did:ma:world#room" "leave" ()) calls))
                ; Re-entering the same room must not :leave it.
                (set! calls ())
                (smoke "enter same" (lambda () (enter "did:ma:world#room-b" "tester")))
                (assert (not (member? (list "did:ma:world#room-b" "leave" ()) calls)))
                "avatar-enter-leaves-old-room"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "avatar-enter-leaves-old-room");
}

#[test]
fn production_avatar_parent_proposal_is_acknowledged_and_held() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.inv: "did:ma:world#inventory")
                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    ())

                (on-event ":parent"
                           (list (make-map "actor" "did:ma:world#lamp"
                                           "parent" "did:ma:me")))
                (assert (equal? calls
                    (list (list "did:ma:world#lamp" "child"
                                (list (make-map "actor" "did:ma:world#lamp"
                                                "parent" "did:ma:me"))))))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#lamp"))
                "parent-handshake-ok"
                "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "parent-handshake-ok");
}

#[test]
fn production_avatar_transfer_commands_match_lambda_ma_rpcs() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (#.my.ctx.inv: "did:ma:world#inventory")
                (define lamp
                    (make-map "actor" "did:ma:world#lamp" "kind" "thing"
                              "parent" "did:ma:world#room" "name" "Lamp"))
                (define box
                    (make-map "actor" "did:ma:world#box" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Box"))
                (define coin
                    (make-map "actor" "did:ma:world#coin" "kind" "thing"
                              "parent" "did:ma:world#inventory" "name" "Coin"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#lamp" lamp
                                                   "did:ma:world#box" box)))
                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#inventory")
                                (equal? method "kind?"))
                           "/ma/container/0.0.1")
                          ((and (equal? actor "did:ma:world#inventory")
                                (equal? method "contents?"))
                           (list coin))
                          ((and (equal? actor "did:ma:world#box")
                                (equal? method "contents?"))
                           (list coin))
                          (else ())))

                (set! calls ())
                (smoke "take" (lambda () (take "Lamp")))
                (assert (equal? calls
                    (list (list "did:ma:world#lamp" "hold" ()))))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#lamp"
                                                      "parent" "did:ma:me")))

                (set! calls ())
                (smoke "take from" (lambda () (take "Coin" "from" "Box")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#box" "take" (list "did:ma:world#coin"))))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#coin"
                                                      "parent" "did:ma:me")))

                (set! calls ())
                (smoke "take-from" (lambda () (take-from "Box" "Coin")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#box" "take" (list "did:ma:world#coin"))))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#coin"
                                                      "parent" "did:ma:me")))

                (set! calls ())
                (smoke "drop" (lambda () (drop)))
                    (let ((reversed (reverse calls)))
                    (assert (equal? (car reversed)
                        (list "did:ma:world#coin" "set-parent"
                            (list "did:ma:world#room"))))
                    (assert (equal? (cadr reversed)
                        (list "did:ma:world#room" "drop"
                            (list "did:ma:world#coin")))))

                (set! calls ())
                (smoke "take-from for put" (lambda () (take-from "Box" "Coin")))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#coin"
                                                      "parent" "did:ma:me")))
                (set! calls ())
                (smoke "put" (lambda () (put "Coin" "in" "Box")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#coin" "put" (list "did:ma:world#box"))))
                "transfer-rpcs-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "transfer-rpcs-ok");
}

#[test]
fn production_avatar_lock_unlock_and_go_with_secret_route_correctly() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (define box
                    (make-map "actor" "did:ma:world#box" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Box"))
                (define mirror
                    (make-map "actor" "did:ma:world#mirror-exit" "kind" "passage"
                              "name" "mirror" "nick" "mirror"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#box" box)
                              "exits" (make-map "mirror" "did:ma:world#mirror-exit")))
                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#room")
                                (equal? method "look"))
                           last-room)
                          ((equal? method "move") ())
                          (else ())))

                (set! calls ())
                (smoke "lock container with secret"
                       (lambda () (lock "Box" "with" "supersecret")))
                (assert (equal? calls
                    (list (list "did:ma:world#box" "lock" (list "supersecret")))))

                (set! calls ())
                (smoke "unlock container with secret"
                       (lambda () (unlock "Box" "with" "supersecret")))
                (assert (equal? calls
                    (list (list "did:ma:world#box" "unlock" (list "supersecret")))))

                (set! calls ())
                (smoke "lock exit with secret"
                       (lambda () (lock "mirror" "with" "sesame")))
                (assert (equal? calls
                    (list (list "did:ma:world#mirror-exit" "lock" (list "sesame")))))

                (set! calls ())
                (smoke "unlock exit" (lambda () (unlock "mirror")))
                (assert (equal? calls
                    (list (list "did:ma:world#mirror-exit" "unlock" ()))))

                (set! calls ())
                (smoke "go" (lambda () (go "mirror")))
                (let ((call (car calls)))
                  (assert (equal? (car call) "did:ma:world#room"))
                  (assert (equal? (cadr call) "move"))
                  (let ((ctx (car (caddr call))))
                    (assert (equal? (map-ref ctx "direction") "mirror"))
                    ; The traverse id is minted from the host random source.
                    (assert (equal? (map-ref ctx "traverseId") "1"))))

                (set! calls ())
                (smoke "unlock exit with secret"
                       (lambda () (unlock "mirror" "with" "sesame")))
                (assert (equal? (car calls)
                    (list "did:ma:world#mirror-exit" "unlock" (list "sesame"))))
                "lock-rpcs-ok"
        "#
    );

    let (value, ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "lock-rpcs-ok");
    assert_eq!(ctx.random_requests.borrow().as_slice(), &[8]);
}

const EQUIP_SETUP: &str = r#"
                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (define box
                    (make-map "actor" "did:ma:world#box" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Box"))
                (define crate
                    (make-map "actor" "did:ma:world#crate" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Crate"))
                (define lamp
                    (make-map "actor" "did:ma:world#lamp" "kind" "thing"
                              "parent" "did:ma:world#room" "name" "Lamp"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#box" box
                                                   "did:ma:world#crate" crate
                                                   "did:ma:world#lamp" lamp)))
                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#lamp")
                                (equal? method "kind?")) "thing")
                          ((equal? method "kind?") "/ma/container/0.0.1")
                          ((equal? method "contents?") ())
                          (else ())))
"#;

const EQUIP_BOX_PHASE: &str = r#"
                ; equip from the room: the same :hold take uses, but the container
                ; is booked into the inventory slot — only once :parent arrives.
                (set! calls ())
                (smoke "equip" (lambda () (equip "Box")))
                (assert (equal? calls
                    (list (list "did:ma:world#box" "kind?" ())
                          (list "did:ma:world#box" "hold" ()))))
                (assert (not (my-inv-if-any)))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#box"
                                                      "parent" "did:ma:me"
                                                      "name" "Box")))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#box"))
                ; never lands in the held slot, and its ctx is cached so the
                ; inventory container itself resolves by name.
                (assert (null? (hand-pool)))
                (assert (equal? (entry-actor (car (resolve-inventory-pool)))
                                "did:ma:world#box"))
"#;

const EQUIP_SAME_PHASE: &str = r#"
                ; re-equipping the same container is a deliberate no-op — no
                ; re-hold or re-book — so a racing :parent re-proposal can
                ; never churn the slot.
                (set! calls ())
                (smoke "equip same" (lambda () (equip "Box")))
                (assert (equal? calls ()))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#box"))
                (assert (null? (hand-pool)))
"#;

const EQUIP_SECOND_PHASE: &str = r#"
                ; a second equip first unequips the old inventory — it lands in
                ; the hand — and the pick-up's make-room step then drops it to
                ; the room, all before the new one's :child ack arrives.
                (set! calls ())
                (smoke "equip second" (lambda () (equip "Crate")))
                ; the old container is already out of the slot and held.
                (assert (not (my-inv-if-any)))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#box"))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#crate"
                                                      "parent" "did:ma:me"
                                                      "name" "Crate")))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#crate"))
                ; the old parent's confirmation that box's drop committed frees
                ; the hand the old container briefly occupied.
                (on-event ":parent" (list (make-map "actor" "did:ma:world#box"
                                                      "parent" "did:ma:world#room")))
                (assert (null? (hand-pool)))
                (let ((r (reverse calls)))
                    (assert (equal? (car r)
                        (list "did:ma:world#crate" "child"
                            (list (make-map "actor" "did:ma:world#crate"
                                            "parent" "did:ma:me"
                                            "name" "Crate")))))
                    (assert (equal? (cadr r)
                        (list "did:ma:world#crate" "hold" ())))
                    (assert (equal? (caddr r)
                        (list "did:ma:world#box" "set-parent"
                            (list "did:ma:world#room"))))
                    (assert (equal? (cadddr r)
                        (list "did:ma:world#room" "drop"
                            (list "did:ma:world#box")))))
"#;

const EQUIP_REFUSAL_PHASE: &str = r#"
                ; equipping a non-container is refused before any :hold.
                (set! calls ())
                (guard (e ((string-contains e "invalid inventory kind") #t)
                          (#t (error (string-append "expected kind refusal, got: " e))))
                    (equip "Lamp")
                    (error "equip did not refuse"))
                (assert (equal? calls (list (list "did:ma:world#lamp" "kind?" ()))))

                ; inv takes no arguments; the bare form just renders.
                (smoke "inv" (lambda () (inv)))
                (guard (e ((string-contains e "usage: inv") #t)
                          (#t (error (string-append "expected usage error, got: " e))))
                    (inv "Box")
                    (error "inv did not refuse"))
                "equip-slot-ok"
"#;

#[test]
fn production_avatar_equip_books_inventory_and_drops_old() {
    let libs = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        "{libs}\n{EQUIP_SETUP}\n{EQUIP_BOX_PHASE}\n{EQUIP_SAME_PHASE}\n\
         {EQUIP_SECOND_PHASE}\n{EQUIP_REFUSAL_PHASE}"
    );
    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "equip-slot-ok");
}

#[test]
fn production_avatar_equip_from_container_and_nested_inv() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (define box
                    (make-map "actor" "did:ma:world#box" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Box"))
                (define chest
                    (make-map "actor" "did:ma:world#chest" "kind" "container"
                              "parent" "did:ma:world#box" "name" "Chest"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#box" box)))
                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#box")
                                (equal? method "contents?")) (list chest))
                          ((equal? method "kind?") "/ma/container/0.0.1")
                          ((equal? method "contents?") ())
                          (else ())))

                ; box becomes the inventory from the room first, so the nested
                ; case below has box as the inv with chest inside it.
                (set! calls ())
                (smoke "equip box" (lambda () (equip "Box")))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#box"
                                                      "parent" "did:ma:me"
                                                      "name" "Box")))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#box"))

                ; the nested case: chest sits inside box, the current inv. Box
                ; resolves via the cached inv-entry and is unequipped at command
                ; time — it lands in the hand — and the pick-up's make-room step
                ; drops it to the room before chest's :child ack ever arrives.
                (set! calls ())
                (smoke "equip nested" (lambda () (equip "Chest" "from" "Box")))
                (assert (not (my-inv-if-any)))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#box"))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#chest"
                                                      "parent" "did:ma:me"
                                                      "name" "Chest")))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#chest"))
                (let ((r (reverse calls)))
                    ; the pick-up is box's :take lock gate, never a :hold.
                    (assert (equal? (car r)
                        (list "did:ma:world#chest" "child"
                            (list (make-map "actor" "did:ma:world#chest"
                                            "parent" "did:ma:me"
                                            "name" "Chest")))))
                    (assert (equal? (cadr r)
                        (list "did:ma:world#box" "take"
                            (list "did:ma:world#chest"))))
                    (assert (equal? (caddr r)
                        (list "did:ma:world#box" "set-parent"
                            (list "did:ma:world#room"))))
                    (assert (equal? (cadddr r)
                        (list "did:ma:world#room" "drop"
                            (list "did:ma:world#box")))))
                "equip-from-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "equip-from-ok");
}

#[test]
fn production_avatar_keep_stows_held_item_in_inventory() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (define box
                    (make-map "actor" "did:ma:world#box" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Box"))
                (define crate
                    (make-map "actor" "did:ma:world#crate" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Crate"))
                (define lamp
                    (make-map "actor" "did:ma:world#lamp" "kind" "thing"
                              "parent" "did:ma:world#room" "name" "Lamp"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#box" box
                                                   "did:ma:world#crate" crate
                                                   "did:ma:world#lamp" lamp)))
                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((equal? method "put") "put-1")
                          ((equal? method "contents?") ())
                          (else ())))

                ; keep with an empty hand errors.
                (guard (e ((string-contains e "not holding anything") #t)
                          (#t (error (string-append "expected empty-hand error, got: " e))))
                    (keep)
                    (error "keep did not refuse"))

                ; keep without an equipped inventory errors.
                (smoke "take lamp" (lambda () (take "Lamp")))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#lamp"
                                                      "parent" "did:ma:me"
                                                      "name" "Lamp")))
                (guard (e ((string-contains e "no inventory equipped") #t)
                          (#t (error (string-append "expected no-inventory error, got: " e))))
                    (keep)
                    (error "keep did not refuse"))

                ; equip the inventory container, then keep stows the held item
                ; inside it — the inventory slot itself is never changed.
                (#.my.ctx.inv: "did:ma:world#box")
                (set! calls ())
                (smoke "keep" (lambda () (keep)))
                (assert (equal? calls
                    (list (list "did:ma:world#lamp" "here" (list "did:ma:world#room"))
                          (list "did:ma:world#box" "here" (list "did:ma:world#room"))
                          (list "did:ma:world#lamp" "put" (list "did:ma:world#box")))))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#box"))
                (assert (equal? (map-ref pending-actions "put-1" #f) #t))
                ; the held slot clears only on the old-parent confirmation.
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#lamp"))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#lamp"
                                                      "parent" "did:ma:world#box"
                                                      "name" "Lamp")))
                (assert (null? (hand-pool)))
                (on-event ":put-event" (list (make-map "action" "put"
                                                       "id" "put-1" "status" "ok")))
                (assert (equal? (map-ref pending-actions "put-1" #f) #f))

                ; keep by name stows the named held item in the same inventory.
                (smoke "take crate" (lambda () (take "Crate")))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#crate"
                                                      "parent" "did:ma:me"
                                                      "name" "Crate")))
                (set! calls ())
                (smoke "keep crate" (lambda () (keep "Crate")))
                (assert (equal? calls
                    (list (list "did:ma:world#crate" "here" (list "did:ma:world#room"))
                          (list "did:ma:world#box" "here" (list "did:ma:world#room"))
                          (list "did:ma:world#crate" "put" (list "did:ma:world#box")))))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#box"))

                ; keeping something you're not holding is refused.
                (guard (e ((string-contains e "you're not holding Lamp") #t)
                          (#t (error (string-append "expected mismatch refusal, got: " e))))
                    (keep "Lamp")
                    (error "keep did not refuse"))
                "keep-stow-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "keep-stow-ok");
}

#[test]
fn production_avatar_take_from_equipped_inventory_never_drops_it() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (define vadsaek
                    (make-map "actor" "did:ma:world#vadsaek" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Vadsæk"))
                (define bag
                    (make-map "actor" "did:ma:world#bag" "kind" "thing"
                              "parent" "did:ma:world#vadsaek" "name" "Bag"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#vadsaek" vadsaek)))
                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "contents?")) (list bag))
                          ((equal? method "kind?") "/ma/container/0.0.1")
                          (else ())))

                ; take the vadsæk from the room, then equip it: the container
                ; moves from the hand slot to the inventory slot.
                (set! calls ())
                (smoke "take" (lambda () (take "Vadsæk")))
                (assert (equal? calls (list (list "did:ma:world#vadsaek" "hold" ()))))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#vadsaek"
                                                      "parent" "did:ma:me"
                                                      "name" "Vadsæk")))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#vadsaek"))
                (set! calls ())
                (smoke "equip" (lambda () (equip "Vadsæk")))
                (assert (equal? calls
                    (list (list "did:ma:world#vadsaek" "kind?" ())
                          (list "did:ma:world#vadsaek" "hold" ()))))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#vadsaek"
                                                      "parent" "did:ma:me"
                                                      "name" "Vadsæk")))
                ; the equipped container left the hand slot and is booked.
                (assert (null? (hand-pool)))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#vadsaek"))

                ; a re-proposal of the equipped container (e.g. a repeated
                ; :hold racing the booking) never lands in the hand slot.
                (on-event ":parent" (list (make-map "actor" "did:ma:world#vadsaek"
                                                      "parent" "did:ma:me"
                                                      "name" "Vadsæk")))
                (assert (null? (hand-pool)))

                ; taking the bag out of the equipped vadsæk drops nothing: the
                ; only relocation call is the container's :take gate.
                (set! calls ())
                (smoke "take from" (lambda () (take "Bag" "from" "Vadsæk")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#vadsaek" "take" (list "did:ma:world#bag"))))
                (assert (not (member? (list "did:ma:world#room" "drop"
                                            (list "did:ma:world#vadsaek")) calls)))
                (assert (not (member? (list "did:ma:world#vadsaek" "set-parent"
                                            (list "did:ma:world#room")) calls)))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#vadsaek"))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#bag"
                                                      "parent" "did:ma:me"
                                                      "name" "Bag")))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#bag"))

                ; defence-in-depth: a stale hand slot naming the inventory
                ; container never drops it nor clears the pointer.
                (set! held-item vadsaek)
                (set! calls ())
                (smoke "take from stale" (lambda () (take "Bag" "from" "Vadsæk")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#vadsaek" "take" (list "did:ma:world#bag"))))
                (assert (not (member? (list "did:ma:world#room" "drop"
                                            (list "did:ma:world#vadsaek")) calls)))
                (assert (not (member? (list "did:ma:world#vadsaek" "set-parent"
                                            (list "did:ma:world#room")) calls)))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#vadsaek"))
                "equip-take-from-safe"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "equip-take-from-safe");
}

const DROP_SETUP: &str = r#"
                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (#.my.ctx.inv: "did:ma:world#vadsaek")
                (define vadsaek
                    (make-map "actor" "did:ma:world#vadsaek" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Vadsæk"))
                (define bag
                    (make-map "actor" "did:ma:world#bag" "kind" "container"
                              "parent" "did:ma:world#vadsaek" "name" "Bag"))
                (define fakkel
                    (make-map "actor" "did:ma:world#fakkel" "kind" "thing"
                              "parent" "did:ma:world#bag" "name" "Fakkel"))
                (define mynt
                    (make-map "actor" "did:ma:world#mynt" "kind" "thing"
                              "parent" "did:ma:world#vadsaek" "name" "Mynt"))
                (define kiste
                    (make-map "actor" "did:ma:world#kiste" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Kiste"))
                (define moent
                    (make-map "actor" "did:ma:world#moent" "kind" "thing"
                              "parent" "did:ma:world#kiste" "name" "Mønt"))
                (define lamp
                    (make-map "actor" "did:ma:world#lamp" "kind" "thing"
                              "parent" "did:ma:world#room" "name" "Lamp"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#vadsaek" vadsaek
                                                   "did:ma:world#kiste" kiste
                                                   "did:ma:world#lamp" lamp)))
                (define calls ())
                (define refuse-take #f)
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "kind?")) "/ma/container/0.0.1")
                          ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "name")) "Vadsæk")
                          ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "contents?")) (list bag mynt))
                          ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "take")) "take-id-3")
                          ((and (equal? actor "did:ma:world#bag")
                                (equal? method "contents?")) (list fakkel))
                          ((and (equal? actor "did:ma:world#bag")
                                (equal? method "take"))
                           (if refuse-take (error "locked") "take-id-1"))
                          ((and (equal? actor "did:ma:world#kiste")
                                (equal? method "contents?")) (list moent))
                          ((and (equal? actor "did:ma:world#kiste")
                                (equal? method "take")) "take-id-2")
                          (else ())))
"#;

const DROP_NESTED_PHASE: &str = r#"
                ; `drop fakkel from bag` resolves the bag as a container packed
                ; inside the equipped vadsæk and sends the ordinary :take.
                (set! calls ())
                (smoke "drop from nested"
                       (lambda () (drop "Fakkel" "from" "Bag")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#bag" "take" (list "did:ma:world#fakkel"))))
                (assert (map-ref drop-pending "did:ma:world#fakkel" #f))
                (assert (null? (hand-pool)))

                ; when the item's :parent proposal arrives it is acknowledged,
                ; then relocated to the room — never held.
                (set! calls ())
                (on-event ":parent" (list (make-map "actor" "did:ma:world#fakkel"
                                                      "parent" "did:ma:me"
                                                      "name" "Fakkel")))
                (assert (equal? calls
                    (list (list "did:ma:world#fakkel" "child"
                                (list (make-map "actor" "did:ma:world#fakkel"
                                                "parent" "did:ma:me"
                                                "name" "Fakkel")))
                          (list "did:ma:world#room" "drop"
                                (list "did:ma:world#fakkel"))
                          (list "did:ma:world#fakkel" "set-parent"
                                (list "did:ma:world#room")))))
                (assert (equal? drop-pending (make-map)))
                (assert (null? (hand-pool)))

                ; `drop fakkel` without `from` reaches the same nested item
                ; through the nested inventory pool and the same :take gate.
                (set! calls ())
                (smoke "drop nested by name"
                       (lambda () (drop "Fakkel")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#bag" "take" (list "did:ma:world#fakkel"))))
"#;

const DROP_SOURCES_PHASE: &str = r#"
                ; `drop mønt from kiste` works when the source container is in
                ; the room — the same reachability take-from already offers.
                (set! calls ())
                (smoke "drop from room container"
                       (lambda () (drop "Mønt" "from" "Kiste")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#kiste" "take" (list "did:ma:world#moent"))))
                (assert (map-ref drop-pending "did:ma:world#moent" #f))

                ; the equipped inventory container itself is a drop source:
                ; `drop mynt from vadsæk` and plain `drop mynt` both route
                ; through vadsæk's own :take gate.
                (set! calls ())
                (smoke "drop from equipped inventory"
                       (lambda () (drop "Mynt" "from" "Vadsæk")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#vadsaek" "take" (list "did:ma:world#mynt"))))
                (set! calls ())
                (smoke "drop direct inventory child"
                       (lambda () (drop "Mynt")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#vadsaek" "take" (list "did:ma:world#mynt"))))
"#;

const DROP_GUARDS_PHASE: &str = r#"
                ; a room child is never a drop target: it is already down.
                (guard (failure
                            ((string-contains failure "no match for") "room-item-safe")
                            (#t (error failure)))
                    (drop "Lamp"))

                ; dropping nothing while the hand is empty stays an error.
                (set! held-item #f)
                (guard (failure
                            ((string-contains failure "you're not holding anything") "empty-hand-safe")
                            (#t (error failure)))
                    (drop))

                ; a refused :take clears the pending drop instead of leaving a
                ; stale entry that could hijack a later proposal.
                (set! drop-pending (make-map))
                (set! refuse-take #t)
                (set! calls ())
                (guard (failure
                            ((string-contains failure "could not drop Fakkel from Bag") "refusal-ok")
                            (#t (error failure)))
                    (drop "Fakkel" "from" "Bag"))
                (assert (equal? drop-pending (make-map)))

                ; dropping the equipped container itself by name is the user's
                ; choice and unbooks the inventory pointer.
                (set! calls ())
                (smoke "drop equipped container"
                       (lambda () (drop "Vadsæk")))
                (assert (member? (list "did:ma:world#room" "drop"
                                       (list "did:ma:world#vadsaek")) calls))
                (assert (member? (list "did:ma:world#vadsaek" "set-parent"
                                       (list "did:ma:world#room")) calls))
                (assert (equal? (my-inv-if-any) #f))
                "drop-nested-ok"
"#;

#[test]
fn production_avatar_drop_reaches_nested_inventory_through_take_gate() {
    let libs = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        "{libs}\n{DROP_SETUP}\n{DROP_NESTED_PHASE}\n{DROP_SOURCES_PHASE}\n\
         {DROP_GUARDS_PHASE}"
    );
    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "drop-nested-ok");
}

#[test]
fn production_avatar_forgets_slots_whose_actor_has_vanished() {
    let libs = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {libs}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#ghost")
                                (member? method (list "set-parent" "kind?")))
                           (error "unknown entity fragment: ghost"))
                          ((and (equal? actor "did:ma:world#crate")
                                (equal? method "set-parent"))
                           (error "set-parent must be requested by current parent"))
                          (else ())))

                ; A hand slot can outlive its actor. The router's unknown-fragment
                ; reply is the only evidence used, so the slot is forgotten and
                ; nothing is silently relocated.
                (set! held-item (make-map "actor" "did:ma:world#ghost"
                                          "kind" "container" "name" "Ghost"))
                (drop)
                (assert (not held-item))
                (assert (member? (list "did:ma:world#room" "drop"
                                       (list "did:ma:world#ghost")) calls))

                ; The same reply clears an equipped slot that has vanished.
                (set! calls ())
                (#.my.ctx.inv: "did:ma:world#ghost")
                (drop "did:ma:world#ghost")
                (assert (not (my-inv-if-any)))

                ; A live item still relocates: the hand is cleared only by the
                ; old parent's later :parent confirmation, never optimistically.
                (set! calls ())
                (set! held-item (make-map "actor" "did:ma:world#lamp"
                                          "kind" "thing" "name" "Lamp"))
                (drop)
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#lamp"))
                (assert (member? (list "did:ma:world#lamp" "set-parent"
                                       (list "did:ma:world#room")) calls))

                ; A live actor's refusal is not evidence of absence: the error
                ; propagates with the action context and the hand keeps it.
                (set! held-item (make-map "actor" "did:ma:world#crate"
                                          "kind" "container" "name" "Crate"))
                (define refusal
                    (guard (failure
                                ((string-contains failure "could not drop it") "refused")
                                (#t (error failure)))
                        (drop)))
                (assert (equal? refusal "refused"))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#crate"))
                "forgets-vanished"
        "#
    );

    let (value, ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "forgets-vanished");
    let output = ctx.output.borrow();
    assert!(
        output.contains("did:ma:world#ghost no longer exists"),
        "expected a vanished-actor note, got: {output:?}"
    );
}

#[test]
fn production_avatar_equip_keeps_unrelated_held_item() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (define lamp
                    (make-map "actor" "did:ma:world#lamp" "kind" "thing"
                              "parent" "did:ma:world#room" "name" "Lamp"))
                (define crate
                    (make-map "actor" "did:ma:world#crate" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Crate"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#lamp" lamp
                                                   "did:ma:world#crate" crate)))
                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#lamp")
                                (equal? method "kind?")) "thing")
                          ((equal? method "kind?") "/ma/container/0.0.1")
                          ((equal? method "contents?") ())
                          (else ())))

                ; hold the lamp, then equip a different container: only the
                ; booked container leaves the hand slot.
                (smoke "take lamp" (lambda () (take "Lamp")))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#lamp"
                                                      "parent" "did:ma:me"
                                                      "name" "Lamp")))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#lamp"))
                (smoke "equip crate" (lambda () (equip "Crate")))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#crate"
                                                      "parent" "did:ma:me"
                                                      "name" "Crate")))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#crate"))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#lamp"))
                "equip-keeps-held"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "equip-keeps-held");
}

const OBJECT_CMDS_PREAMBLE: &str = r#"
                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (#.my.ctx.inv: "did:ma:world#inventory")
                (#.my.ctx.nick: "tester")

                (define lamp
                    (make-map "actor" "did:ma:world#lamp" "kind" "thing"
                              "parent" "did:ma:world#room" "name" "Lamp"))
                (define vase
                    (make-map "actor" "did:ma:world#vase" "kind" "thing"
                              "parent" "did:ma:world#room" "name" "Vase"))
                (define box
                    (make-map "actor" "did:ma:world#box" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Box"))
                (define coin
                    (make-map "actor" "did:ma:world#coin" "kind" "thing"
                              "parent" "did:ma:world#inventory" "name" "Coin"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#lamp" lamp
                                                   "did:ma:world#vase" vase
                                                   "did:ma:world#box" box)))

                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#inventory")
                                (equal? method "kind?"))
                           "/ma/container/0.0.1")
                          ((and (equal? actor "did:ma:world#inventory")
                                (equal? method "contents?"))
                           (list coin))
                          ((and (equal? actor "did:ma:world#box")
                                (equal? method "contents?"))
                           (list coin))
                          ((equal? method "contents?") ())
                          ((equal? method "owner?") "did:ma:owner")
                          (else ())))
"#;

fn object_commands_test_source(body: &str) -> String {
    let libs = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    format!("{libs}\n{OBJECT_CMDS_PREAMBLE}\n{body}")
}

#[test]
fn production_avatar_take_variants_resolve_and_route() {
    let source = object_commands_test_source(
        r#"
                ; take from the room → :hold directly on the resolved actor.
                (set! calls ())
                (smoke "take room" (lambda () (take "Lamp")))
                (assert (equal? calls
                    (list (list "did:ma:world#lamp" "hold" ()))))

                ; taking a second thing while already holding drops the current one first.
                (on-event ":parent" (list (make-map "actor" "did:ma:world#lamp"
                                                      "parent" "did:ma:me")))
                (set! calls ())
                (smoke "take while holding" (lambda () (take "Vase")))
                (let ((r (reverse calls)))
                    (assert (equal? (car r) (list "did:ma:world#vase" "hold" ())))
                    (assert (equal? (cadr r)
                        (list "did:ma:world#lamp" "set-parent" (list "did:ma:world#room"))))
                    (assert (equal? (caddr r)
                        (list "did:ma:world#room" "drop" (list "did:ma:world#lamp")))))
                (held-clear!)

                ; take from a container → the container's :take.
                (set! calls ())
                (smoke "take from container" (lambda () (take "Coin" "from" "Box")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#box" "take" (list "did:ma:world#coin"))))
                (held-clear!)

                ; take-from is the positional alias for the same verb.
                (set! calls ())
                (smoke "take-from" (lambda () (take-from "Box" "Coin")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#box" "take" (list "did:ma:world#coin"))))
                "take-variants-ok"
        "#,
    );
    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "take-variants-ok");
}

#[test]
fn production_avatar_put_and_drop_route_to_actors() {
    let source = object_commands_test_source(
        r#"
                ; put into a container → the item's :put.
                (set! calls ())
                (smoke "put" (lambda () (put "Coin" "in" "Box")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#coin" "put" (list "did:ma:world#box"))))
                (held-clear!)

                ; drop a held item (no argument).
                (on-event ":parent" (list (make-map "actor" "did:ma:world#coin"
                                                      "parent" "did:ma:me")))
                (set! calls ())
                (smoke "drop" (lambda () (drop)))
                (let ((r (reverse calls)))
                    (assert (equal? (car r)
                        (list "did:ma:world#coin" "set-parent" (list "did:ma:world#room"))))
                    (assert (equal? (cadr r)
                        (list "did:ma:world#room" "drop" (list "did:ma:world#coin")))))
                (held-clear!)

                ; drop a held item by name.
                (on-event ":parent" (list (make-map "actor" "did:ma:world#coin"
                                                      "parent" "did:ma:me"
                                                      "name" "Coin")))
                (set! calls ())
                (smoke "drop by name" (lambda () (drop "Coin")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#coin" "set-parent" (list "did:ma:world#room"))))
                "put-drop-ok"
        "#,
    );
    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "put-drop-ok");
}

#[test]
fn production_avatar_recycle_routes_to_owned_actor() {
    let source = object_commands_test_source(
        r#"
                ; recycle an owned object.
                (set! calls ())
                (smoke "recycle" (lambda () (recycle "Lamp")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#lamp" "recycle" ())))
                (held-clear!)

                ; recycle an object inside a container.
                (set! calls ())
                (smoke "recycle in container" (lambda () (recycle "Coin" "in" "Box")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#coin" "recycle" ())))
                "recycle-ok"
        "#,
    );
    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "recycle-ok");
}

#[test]
fn production_avatar_prop_setters_are_command_sugar() {
    let source = object_commands_test_source(
        r#"
                ; name/describe/nick are prop sugar.
                (set! calls ())
                (smoke "name" (lambda () (name "Lamp" "as" "Desk Lamp")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#lamp" "prop" (list "name" "Desk Lamp"))))
                (set! calls ())
                (smoke "describe" (lambda () (describe "Lamp" "as" "A warm lamp.")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#lamp" "prop" (list "description" "A warm lamp."))))
                (set! calls ())
                (smoke "nick" (lambda () (nick "Lamp" "as" "The Lamp")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#lamp" "prop" (list "nick" "The Lamp"))))
                "prop-sugar-ok"
        "#,
    );
    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "prop-sugar-ok");
}

#[test]
fn production_avatar_owner_and_claim_route_to_actor() {
    let source = object_commands_test_source(
        r#"
                ; owner and claim route to the resolved actor's RPC.
                (set! calls ())
                (smoke "owner" (lambda () (owner "Lamp")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#lamp" "owner?" ())))
                (set! calls ())
                (smoke "claim" (lambda () (claim "Lamp")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#lamp" "claim" ())))
                (set! calls ())
                (smoke "claim secret" (lambda () (claim "Lamp" "hunter2")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#lamp" "claim" (list "hunter2"))))
                "owner-claim-ok"
        "#,
    );
    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "owner-claim-ok");
}

#[test]
fn production_avatar_go_traverses_exit_and_enters_target() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (#.my.ctx.inv: "did:ma:world#inventory")
                (#.my.ctx.nick: "tester")

                (set! last-room
                    (make-map "actor" "did:ma:world#room" "name" "Room"
                              "children" (make-map)
                              "exits" (make-map "hull" "did:ma:world#exit-hull")))

                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((equal? method "move") ())
                          ((equal? method "enter")
                           (make-map "parent" "did:ma:world#elsewhere"
                                     "nick" "tester"))
                          ((equal? method "look") last-room)
                          (else ())))

                (go "hull")

                ; One :move ctx goes to the current room, carrying a fresh
                ; random traverse id. No exit actor is addressed directly.
                (assert (equal? (length calls) 1))
                (let ((call (car calls)))
                  (assert (equal? (car call) "did:ma:world#room"))
                  (assert (equal? (cadr call) "move"))
                  (let ((ctx (car (caddr call))))
                    (assert (equal? (map-ref ctx "direction") "hull"))
                    (assert (equal? (map-ref ctx "traverseId") "1"))))

                ; The passage answers through the room with the established
                ; destination and the key to present there.
                (on-event ":move"
                          (list (make-map "traverseId" "1"
                                          "exit" "did:ma:world#elsewhere"
                                          "key" "ticket-1")))

                (let ((enter (cadr calls)))
                  (assert (equal? (car enter) "did:ma:world#elsewhere"))
                  (assert (equal? (cadr enter) "enter"))
                  (let ((ctx (car (caddr enter))))
                    (assert (equal? (map-ref ctx "did") "did:ma:me"))
                    (assert (equal? (map-ref ctx "traverseId") "1"))
                    (assert (equal? (map-ref ctx "key") "ticket-1"))))

                ; The room address was updated from the entry reply.
                (assert (equal? (#.my.ctx.room) "did:ma:world#elsewhere"))
                "avatar-go-ok"
        "#
    );

    let (value, ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "avatar-go-ok");
    assert_eq!(ctx.random_requests.borrow().as_slice(), &[8]);
}

#[test]
fn production_avatar_go_mints_a_fresh_random_traverse_id() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (set! last-room
                    (make-map "actor" "did:ma:world#room" "name" "Room"
                              "children" (make-map)
                              "exits" (make-map "hull" "did:ma:world#exit-hull")))

                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    ())
                (define (last-move-ctx)
                    (car (caddr (car calls))))

                ; Each new walk asks the host CSPRNG for a new 8-byte traverse id.
                (go "hull")
                (assert (equal? (map-ref (last-move-ctx) "traverseId") "1"))
                ; Finish/abandon the first intent: a second go is then a new walk.
                (set! live-traversal #f)
                (set! calls ())
                (go "hull")
                (assert (equal? (map-ref (last-move-ctx) "traverseId") "2"))
                "traverse-id-random-ok"
        "#
    );

    let (value, ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "traverse-id-random-ok");
    assert_eq!(ctx.random_requests.borrow().as_slice(), &[8, 8]);
}

#[test]
fn production_avatar_repeated_go_reuses_the_live_traverse_id() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (set! last-room
                    (make-map "actor" "did:ma:world#room" "name" "Room"
                              "children" (make-map)
                              "exits" (make-map
                                        "hull" "did:ma:world#exit-hull"
                                        "gate" "did:ma:world#exit-gate")))

                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    ())
                (define (last-move-ctx)
                    (car (caddr (car (reverse calls)))))

                (go "hull")
                (go "hull")
                (assert (= (length calls) 2))
                (assert (equal? (map-ref (last-move-ctx) "traverseId") "1"))

                ; A different direction is a different intent and is refused
                ; while the first one is still live.
                (assert (string? (guard (e (#t e)) (go "gate"))))
                "reuse-live-id"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "reuse-live-id");
}

#[test]
fn production_avatar_go_ignores_a_foreign_move_answer() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (#.my.ctx.nick: "tester")
                (set! last-room
                    (make-map "actor" "did:ma:world#room" "name" "Room"
                              "children" (make-map)
                              "exits" (make-map "hull" "did:ma:world#exit-hull")))

                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((equal? method "move") ())
                          ((equal? method "enter")
                           (make-map "parent" "did:ma:world#elsewhere"
                                     "nick" "tester"))
                          ((equal? method "look") last-room)
                          (else ())))

                (go "hull")
                (assert (= (length calls) 1))

                ; An answer for a traverse id we never minted is noise.
                (on-event ":move"
                          (list (make-map "traverseId" "999"
                                          "exit" "did:ma:world#elsewhere"
                                          "key" "foreign")))
                (assert (= (length calls) 1))
                (assert (equal? (#.my.ctx.room) "did:ma:world#room"))

                ; The live id completes the walk and nothing else can.
                (on-event ":move"
                          (list (make-map "traverseId" "1"
                                          "exit" "did:ma:world#elsewhere"
                                          "key" "ticket-1")))
                (assert (equal? (#.my.ctx.room) "did:ma:world#elsewhere"))
                (assert (equal? (car (cadr calls)) "did:ma:world#elsewhere"))
                "foreign-move-ignored"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "foreign-move-ignored");
}

#[test]
fn production_avatar_entry_destination_child_is_not_left() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.ctx.room: "did:ma:world#room")
                (set! last-room
                    (make-map "actor" "did:ma:world#room" "name" "Room"
                              "children" (make-map)))
                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (list ":ok"))

                ; The destination may broadcast :child before the entry reply.
                (set! live-traversal
                      (make-map "traverseId" "1"
                                "source" "did:ma:world#room"
                                "direction" "hull"
                                "phase" "entering"
                                "destination" "did:ma:world#elsewhere"))
                (on-event ":child"
                          (list (make-map "actor" "did:ma:me"
                                          "parent" "did:ma:world#elsewhere"
                                          "parent-ctx"
                                          (make-map "actor" "did:ma:world#elsewhere"
                                                    "kind" "room"
                                                    "name" "Elsewhere"
                                                    "children" (make-map)))))
                (assert (not (member? (list "did:ma:world#elsewhere" "leave" ()) calls)))
                (assert (equal? (map-ref last-room "name" "") "Elsewhere"))

                ; Once the entry is no longer live, an unrelated room is stale.
                (set! live-traversal #f)
                (on-event ":child"
                          (list (make-map "actor" "did:ma:me"
                                          "parent" "did:ma:world#other"
                                          "parent-ctx"
                                          (make-map "actor" "did:ma:world#other"
                                                    "kind" "room"
                                                    "name" "Other"
                                                    "children" (make-map)))))
                (assert (member? (list "did:ma:world#other" "leave" ()) calls))
                "pending-child-kept"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "pending-child-kept");
}

#[test]
fn production_avatar_go_resolves_a_partial_exit_name() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (set! last-room
                    (make-map "actor" "did:ma:world#room" "name" "Room"
                              "children" (make-map)
                              "exits" (make-map "hanging rope" "did:ma:world#rope"
                                                "north" "did:ma:world#north")))

                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    ())

                ; A partial word selects the exit whose local name contains it;
                ; the room still receives that exit's exact local name.
                (go "rope")
                (assert (equal? (length calls) 1))
                (assert (equal? (car (car calls)) "did:ma:world#room"))
                (assert (equal? (cadr (car calls)) "move"))
                (assert (equal? (map-ref (car (caddr (car calls))) "direction")
                                "hanging rope"))

                ; A multi-word spelling joins and resolves to the same name.
                (set! calls ())
                (go "hanging" "rope")
                (assert (equal? (map-ref (car (caddr (car calls))) "direction")
                                "hanging rope"))
                "exit-name-resolve-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "exit-name-resolve-ok");
}

#[test]
fn production_avatar_go_reports_ambiguous_exit_names() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (set! last-room
                    (make-map "actor" "did:ma:world#room" "name" "Room"
                              "children" (make-map)
                              "exits" (make-map "hanging rope" "did:ma:world#rope"
                                                "coiled rope" "did:ma:world#coil")))

                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    ())

                ; Two exits contain "rope": report the candidates and send nothing.
                (define failure (guard (e (#t e)) (go "rope") "no-error"))
                (assert (string-contains failure "matches more than one"))
                (assert (null? calls))
                "exit-name-ambiguous-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "exit-name-ambiguous-ok");
}

#[test]
fn production_avatar_follows_its_own_dig_through_the_new_passage() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (set! last-room
                    (make-map "actor" "did:ma:world#room" "name" "Room"
                              "children" (make-map)
                              "exits" (make-map "down" "did:ma:world#passage-down")))

                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (if (equal? method "look") last-room ()))

                ; Another occupant dug: we watch, but do not walk for them.
                (on-event ":event"
                          (list ":dig"
                                (make-map "did" "did:ma:other" "name" "Other")
                                "down"))
                (assert (equal? (length calls) 1))

                (set! calls ())
                ; Our own dig is keyed by the sender's #inbox DID-URL; the
                ; avatar must recognise the bare identity behind it and walk
                ; the passage the room has now installed.
                (on-event ":event"
                          (list ":dig"
                                (make-map "did" "did:ma:me#inbox" "name" "Fiona")
                                "down"))
                (assert (equal? (length calls) 2))
                (let ((move (cadr calls)))
                  (assert (equal? (car move) "did:ma:world#room"))
                  (assert (equal? (cadr move) "move"))
                  (let ((ctx (car (caddr move))))
                    (assert (equal? (map-ref ctx "direction") "down"))
                    (assert (equal? (map-ref ctx "traverseId") "1"))))
                "dig-follow-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "dig-follow-ok");
}

#[test]
fn production_avatar_go_blocked_exit_does_not_reenter() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (#.my.ctx.nick: "tester")

                (set! last-room
                    (make-map "actor" "did:ma:world#room" "name" "Room"
                              "children" (make-map)
                              "exits" (make-map "mirror" "did:ma:world#exit-mirror")))

                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    ())

                (go "mirror")

                ; One :move ctx goes to the room; no exit actor is addressed.
                (assert (equal? (length calls) 1))
                (let ((call (car calls)))
                  (assert (equal? (car call) "did:ma:world#room"))
                  (assert (equal? (cadr call) "move"))
                  (let ((ctx (car (caddr call))))
                    (assert (equal? (map-ref ctx "direction") "mirror"))
                    (assert (equal? (map-ref ctx "traverseId") "1"))))

                ; A denied passage answers with :deny and never re-enters a room.
                (on-event ":move"
                          (list (make-map "traverseId" "1"
                                          "deny" "The way is locked.")))
                (assert (equal? (length calls) 1))
                "avatar-go-blocked-ok"
        "#
    );

    let (value, ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "avatar-go-blocked-ok");
    assert_eq!(ctx.output.borrow().as_str(), "The way is locked.");
    assert_eq!(ctx.random_requests.borrow().as_slice(), &[8]);
}

#[test]
fn production_split_command_parses_reserved_keyword_slots() {
    let source = ["stdlib", "avatar"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                ; Required keyword with before and after.
                (assert (equal? (split-command! (list "lampe" "in" "vadsæk") "in" "usage" #t)
                                (list (list "lampe") (list "vadsæk"))))
                ; Optional keyword absent leaves after as #f.
                (assert (equal? (split-command! (list "lampe") "from" "usage" #f)
                                (list (list "lampe") #f)))
                ; Optional keyword present captures after.
                (assert (equal? (split-command! (list "lampe" "from" "vadsæk") "from" "usage" #f)
                                (list (list "lampe") (list "vadsæk"))))

                ; Errors: empty before, missing required keyword, empty after.
                (assert (equal? (guard (e (#t "raised")) (split-command! () "in" "usage" #t) "returned")
                                "raised"))
                (assert (equal? (guard (e (#t "raised")) (split-command! (list "lampe") "in" "usage" #t) "returned")
                                "raised"))
                (assert (equal? (guard (e (#t "raised")) (split-command! (list "lampe" "in") "in" "usage" #t) "returned")
                                "raised"))
                ; Optional keyword present but empty after is also an error
                ; (take <item> from / forge <kind> named <name> in).
                (assert (equal? (guard (e (#t "raised")) (split-command! (list "lampe" "from") "from" "usage" #f) "returned")
                                "raised"))
                "split-command-ok"
                "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "split-command-ok");
}

#[test]
fn production_parse_trigger_rule_builds_flat_terms() {
    let source = ["stdlib", "avatar"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                ; Flat positional rule with a numeric threshold.
                (define r1 (parse-trigger-rule (list "salute" ":arrive" "every" "2" "narrate_to" "Velkommen" "tilbake")))
                (assert (equal? r1 (list "salute" ":arrive" "every" 2 "narrate_to" "Velkommen tilbake")))

                ; Explicit DID scope with a one-shot threshold.
                (define r2 (parse-trigger-rule (list "joke" "num_jokes" "did" "did:ma:bob" "count" "3" "narrate" "Haha")))
                (assert (equal? r2 (list "joke" "num_jokes" "did" "did:ma:bob" "count" 3 "narrate" "Haha")))

                ; once carries no threshold; an absent condition defaults to every 1.
                (define r3 (parse-trigger-rule (list "first" ":arrive" "once" "narrate" "Velkommen")))
                (assert (equal? r3 (list "first" ":arrive" "once" "narrate" "Velkommen")))
                (define r4 (parse-trigger-rule (list "plain" ":arrive" "narrate" "Hei")))
                (assert (equal? r4 (list "plain" ":arrive" "every" 1 "narrate" "Hei")))

                ; Prose spans are translated to parts (the actor evaluates them).
                (define r5 (parse-trigger-rule (list "first" ":arrive" "once" "narrate_to" "This is the first time you enter this room, (did-name)!")))
                (assert (equal? r5 (list "first" ":arrive" "once" "narrate_to" "This is the first time you enter this room, " (list ":did-name") "!")))
                (define r6 (parse-trigger-rule (list "farvel" ":arrive" "every" "10" "narrate" "Du har vært her (did-counter :arrive) ganger")))
                (assert (equal? r6 (list "farvel" ":arrive" "every" 10 "narrate" "Du har vært her " (list ":did-counter" ":arrive") " ganger")))

                ; Malformed rules raise the usage error.
                (assert (equal? (guard (e (#t "raised")) (parse-trigger-rule (list "x")) "returned") "raised"))
                (assert (equal? (guard (e (#t "raised")) (parse-trigger-rule (list "x" "c" "narrate")) "returned") "raised"))
                "parse-trigger-rule-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "parse-trigger-rule-ok");
}

#[test]
fn production_forge_rejects_did_name() {
    let source = ["stdlib", "runtime", "avatar"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                ; A name must never be a DID or DID-URL: the resolver treats a
                ; leading did:ma: as an address, so a name shaped like one is
                ; unresolvable. Both bare and fragmented forms are rejected.
                (assert (equal? (guard (e (#t "raised"))
                                  (forge "thing" "named" "did:ma:world#lamp")
                                  "returned")
                                "raised"))
                (assert (equal? (guard (e (#t "raised"))
                                  (forge "thing" "named" "did:ma:world")
                                  "returned")
                                "raised"))
                "forge-did-name-ok"
                "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "forge-did-name-ok");
}

#[test]
fn production_avatar_forge_targets_room_and_holds_the_created_thing() {
    // forge has no `in <target>`: the creating room is asked to make the
    // thing, the new actor is born with this avatar as parent, and its
    // genesis :parent proposal books it into the avatar's hand — after the
    // hand is cleared (drop-held-to-room!), exactly like take.
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (if (equal? method "forge")
                      "did:ma:world#new-thing"
                      ()))

                (set! calls ())
                ; First put a lamp in the hand, like a previous take.
                (on-event ":parent"
                           (list (make-map "actor" "did:ma:world#lamp"
                                           "parent" "did:ma:me")))
                (assert (equal? (entry-actor (car (hand-pool)))
                                "did:ma:world#lamp"))

                (set! calls ())
                (forge "thing" "named" "Brass Lamp")
                ; The held lamp is dropped to the room first so the hand slot
                ; is ready, then the current room is asked to forge.
                (assert (equal? calls
                    (list (list "did:ma:world#room" "drop"
                                (list "did:ma:world#lamp"))
                          (list "did:ma:world#lamp" "set-parent"
                                (list "did:ma:world#room"))
                          (list "did:ma:world#room" "forge"
                                (list (make-map "kind" "thing"
                                                "name" "Brass Lamp"))))))

                ; The forged actor's genesis proposes itself to the avatar;
                ; the ordinary handshake books it as held.
                (on-event ":parent"
                           (list (make-map "actor" "did:ma:world#new-thing"
                                           "parent" "did:ma:me")))
                (assert (equal? (entry-actor (car (hand-pool)))
                                "did:ma:world#new-thing"))
                "forge-held-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "forge-held-ok");
}

#[test]
fn production_find_takes_a_hidden_object_only_when_within_reach() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (#.my.ctx.inv: "did:ma:world#inventory")
                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#duckie") (equal? method "parent?"))
                           "did:ma:world#room")
                          ((and (equal? actor "did:ma:world#duckie") (equal? method "name"))
                           "Duckie")
                          ((and (equal? actor "did:ma:world#ghost") (equal? method "parent?"))
                           "did:ma:world#elsewhere")
                          (else ())))

                (set! calls ())
                (smoke "find" (lambda () (find "did:ma:world#duckie")))
                (assert (equal? calls
                    (list (list "did:ma:world#duckie" "parent?" ())
                          (list "did:ma:world#duckie" "hold" ())
                          (list "did:ma:world#duckie" "name" ()))))

                (set! calls ())
                (define found-elsewhere?
                    (guard (failure (#t #t)) (find "did:ma:world#ghost") #f))
                (assert found-elsewhere?)
                "find-ok"
        "#
    );

    let (value, ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "find-ok");
    assert_eq!(ctx.output.borrow().as_str(), "You found Duckie.");
}

#[test]
fn production_avatar_resolves_room_and_inventory_children_or_reports_ambiguity() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.ctx.room: "did:ma:world#room")
                (define direct-attila
                    (make-map "actor" "did:ma:attila" "did" "did:ma:attila"
                                        "kind" "agent" "name" "Attila" "nick" "Attila"
                                        "description" "A direct DID presence."))
                (define agent-attila
                    (make-map "actor" "did:ma:world#attila" "name" "Attila"
                                        "nick" "Attila" "kind" "agent"
                                        "description" "An agent."))
                (define lamp
                    (make-map "actor" "did:ma:world#lamp" "kind" "thing" "name" "Lamp"
                                        "description" "A lamp."))
                (define inventory-coin
                    (make-map "actor" "did:ma:world#coin" "kind" "thing" "name" "Coin"
                                        "description" "An inventory coin."))
                (define room-duckie
                    (make-map "actor" "did:ma:world#room-duckie"
                                        "kind" "thing"
                                        "parent" "did:ma:world#room"
                                        "name" "Rubber Duckie" "nick" "Duckie"))
                (define inventory-duckie
                    (make-map "actor" "did:ma:world#inventory-duckie"
                                        "kind" "thing"
                                        "parent" "did:ma:world#inventory"
                                        "name" "Rubber Duckie" "nick" "Duckie"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room" "name" "The Construct"
                                        "children" (make-map "did:ma:attila" direct-attila
                                                             "did:ma:world#attila" agent-attila
                                                             "did:ma:world#lamp" lamp
                                                             "did:ma:world#room-duckie" room-duckie)
                                        "exits" (make-map "mirror" "did:ma:world#mirror")))
                (#.my.ctx.inv: "did:ma:world#inventory")

                (define (actor-call actor method . params)
                    (cond ((and (equal? actor "did:ma:world#inventory")
                              (equal? method "kind?"))
                          "/ma/container/0.0.1")
                         ((and (equal? actor "did:ma:world#inventory")
                              (equal? method "contents?"))
                          (list inventory-coin inventory-duckie))
                         (else actor)))

                (assert (equal? (command "Lamp" "probe") "did:ma:world#lamp"))
                (assert (equal? (command "Mirror" "probe") "did:ma:world#mirror"))
                (assert (equal? (command "Coin" "probe") "did:ma:world#coin"))

                (guard (failure
                        ((and (string-contains failure "matches more than one")
                              (string-contains failure "did:ma:attila")
                              (string-contains failure "did:ma:world#attila")) #t)
                        (#t (error failure)))
                    (command "Attila" "probe"))

                (guard (failure
                        ((and (string-contains failure
                                "Rubber Duckie \"Duckie\" (did:ma:world#room-duckie) in The Construct")
                              (string-contains failure
                                "Rubber Duckie \"Duckie\" (did:ma:world#inventory-duckie) in inventory")) #t)
                        (#t (error failure)))
                    (command "Duckie" "probe"))

                (assert (equal?
                    (describe-candidate
                        (make-map "actor" "did:ma:world#boxed-duckie"
                                  "parent" "did:ma:world#box"
                                  "name" "Rubber Duckie" "nick" "Duckie"))
                    "Rubber Duckie \"Duckie\" (did:ma:world#boxed-duckie)"))

                (set! last-room
                    (make-map "actor" "did:ma:world#room" "name" "The Construct"
                                        "children" (make-map "did:ma:attila" direct-attila
                                                             "did:ma:world#lamp" lamp)
                                        "exits" (make-map "mirror" "did:ma:world#mirror")))
                (look "Coin")
                "room-child-resolver-ok"
                "#
    );

    let (value, test_ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "room-child-resolver-ok");
    assert_eq!(
        test_ctx.output.borrow().as_str(),
        "Coin\nAn inventory coin."
    );
}

#[test]
fn production_avatar_inventory_word_resolves_like_any_other_name() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                ; the equipped inventory container is named "Vadsæk", and the
                ; room also holds a leftover container literally named "inventory".
                (#.my.ctx.inv: "did:ma:world#vadsaek")
                (define room-inventory
                    (make-map "actor" "did:ma:world#room-inventory" "kind" "container"
                              "parent" "did:ma:world#room" "name" "inventory"))
                (define vadsaek
                    (make-map "actor" "did:ma:world#vadsaek" "kind" "container"
                              "parent" "did:ma:me" "name" "Vadsæk"))
                (define coin
                    (make-map "actor" "did:ma:world#coin" "kind" "thing"
                              "parent" "did:ma:world#vadsaek" "name" "Coin"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#room-inventory" room-inventory)))
                ; the equipped container's cached ctx puts it in the pool.
                (set! inv-entry vadsaek)

                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "kind?")) "/ma/container/0.0.1")
                          ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "contents?")) (list coin))
                          (else actor)))

                ; "inventory" resolves by name, like any other word: the room child.
                (assert (equal? (command "inventory" "probe") "did:ma:world#room-inventory"))
                ; "inv" gets no special treatment either: nothing is named "inv".
                (guard (e ((string-contains e "no match for") #t)
                          (#t (error (string-append "expected no-match, got: " e))))
                    (command "inv" "probe")
                    (error "inv did not no-match"))
                ; the equipped container resolves by its own name.
                (assert (equal? (command "vadsæk" "probe") "did:ma:world#vadsaek"))

                ; take routes the room child's :hold, never the equipped slot's.
                (set! calls ())
                (smoke "take inventory" (lambda () (take "inventory")))
                (assert (equal? calls
                    (list (list "did:ma:world#room-inventory" "hold" ()))))
                "inventory-word-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "inventory-word-ok");
}

#[test]
fn production_avatar_inv_renders_held_and_equipped_separately() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (#.my.ctx.inv: "did:ma:world#vadsaek")
                (define vadsaek
                    (make-map "actor" "did:ma:world#vadsaek" "kind" "container"
                              "parent" "did:ma:me" "name" "Vadsæk"))
                (define bag
                    (make-map "actor" "did:ma:world#bag" "kind" "thing"
                              "parent" "did:ma:world#vadsaek" "name" "Bag"))
                (define lamp
                    (make-map "actor" "did:ma:world#lamp" "kind" "thing"
                              "parent" "did:ma:me" "name" "Lamp"))
                (set! inv-entry vadsaek)
                (set! held-item lamp)
                (define contents-list (list bag))
                (define (actor-call actor method . params)
                    (cond ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "contents?")) contents-list)
                          (else ())))

                ; held and equipped container are distinct lines.
                (inv)
                ; empty equipped container, nothing held.
                (set! held-item #f)
                (set! contents-list ())
                (inv)
                ; no inventory configured at all.
                (#.my.ctx.inv:)
                (set! inv-entry #f)
                (inv)
                "inv-render-ok"
        "#
    );

    let (value, test_ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "inv-render-ok");
    assert_eq!(
        test_ctx.output.borrow().as_str(),
        "holding Lamp\nthe equipped Vadsæk contains Bag\n\
         holding nothing\nthe equipped Vadsæk contains nothing\n\
         holding nothing\n"
    );
}

#[test]
fn production_avatar_inv_restores_name_after_reload() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                ; a reload persists only the inventory DID; the cached ctx
                ; snapshot (inv-entry) is gone.
                (#.my.ctx.inv: "did:ma:world#vadsaek")
                (define bag
                    (make-map "actor" "did:ma:world#bag" "kind" "thing"
                              "parent" "did:ma:world#vadsaek" "name" "Bag"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map)))
                (define calls ())
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "kind?")) "/ma/container/0.0.1")
                          ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "name")) "Vadsæk")
                          ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "contents?")) (list bag))
                          (else #f)))

                ; the view asks the container for its name instead of printing
                ; the bare DID.
                (inv)
                ; the resolver can match the equipped container by name again.
                (assert (equal? (resolve-one "vadsæk") "did:ma:world#vadsaek"))
                (assert (member? (list "did:ma:world#vadsaek" "name" ()) calls))

                ; a container that can't answer keeps the DID as last resort.
                (#.my.ctx.inv: "did:ma:world#silent")
                (inv)
                "inv-reload-ok"
        "#
    );

    let (value, test_ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "inv-reload-ok");
    assert_eq!(
        test_ctx.output.borrow().as_str(),
        "holding nothing\nthe equipped Vadsæk contains Bag\n\
         holding nothing\nthe equipped did:ma:world#silent contains nothing\n"
    );
}

#[test]
fn production_avatar_put_into_equipped_inventory_resolves_container_after_reload() {
    // The reported bug: `put bag in vadsæk` failed with "no match for vadsæk"
    // even though vadsæk was the equipped inventory. After a reload only the
    // inventory DID survives; the equipped container itself must still be
    // resolvable by name (its current :name answers for it) so the `in` slot
    // of put finds it beside its contents.
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                ; a reload persists only the inventory DID; the cached ctx
                ; snapshot (inv-entry) is gone.
                (#.my.ctx.inv: "did:ma:world#vadsaek")
                (define bag
                    (make-map "actor" "did:ma:world#bag" "kind" "container"
                              "parent" "did:ma:world#room" "name" "bag"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#bag" bag)))
                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "kind?")) "/ma/container/0.0.1")
                          ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "name")) "vadsæk")
                          ((and (equal? actor "did:ma:world#vadsaek")
                                (equal? method "contents?")) ())
                          (else #f)))

                ; bag is a room child; the equipped inventory container resolves
                ; by its current name and receives the :put as the target.
                (set! calls ())
                (smoke "put bag in vadsæk" (lambda () (put "bag" "in" "vadsæk")))
                (assert (equal? (car (reverse calls))
                    (list "did:ma:world#bag" "put" (list "did:ma:world#vadsaek"))))
                "put-in-equipped-inventory-ok"
        "#
    );
    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "put-in-equipped-inventory-ok");
}

#[test]
fn production_avatar_give_sends_a_claim_offer_to_one_person() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:bob")
                (define bob
                    (make-map "did" "did:ma:bob" "actor" "did:ma:bob"
                              "kind" "h00man" "name" "Bob" "nick" "Bob"))
                (define alice
                    (make-map "did" "did:ma:alice" "actor" "did:ma:alice"
                              "kind" "h00man" "name" "Alice" "nick" "Alice"))
                (define duckie
                    (make-map "actor" "did:ma:world#duckie"
                              "kind" "thing" "name" "Rubber Duckie" "nick" "Duckie"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:bob" bob
                                                   "did:ma:alice" alice
                                                   "did:ma:world#duckie" duckie)))

                (define call-order "")
                (define called-actor "")
                (define called-method "")
                (define called-args ())
                (define sent-to "")
                (define sent-body "")
                (define (random n) 123456789)
                (define (actor-call actor method . args)
                    (set! call-order (string-append call-order "rpc "))
                    (set! called-actor actor)
                    (set! called-method method)
                    (set! called-args args)
                    nil)
                (define (msg-send target body)
                    (set! call-order (string-append call-order "msg"))
                    (set! sent-to target)
                    (set! sent-body body)
                    (list ":ok" "message-1"))

                (give "Duckie" "to" "Alice")
                (assert (equal? call-order "rpc msg"))
                (assert (equal? called-actor "did:ma:world#duckie"))
                (assert (equal? called-method "set-recovery-secret"))
                (assert (equal? called-args (list "123456789-123456789-123456789")))
                (assert (equal? sent-to "did:ma:alice"))
                (assert (string-contains sent-body "Bob wants to give you Duckie."))
                (assert (string-contains sent-body
                    "claim did:ma:world#duckie 123456789-123456789-123456789"))

                (set! call-order "")
                (claim "did:ma:world#duckie" "123456789-123456789-123456789")
                (assert (equal? called-actor "did:ma:world#duckie"))
                (assert (equal? called-method "claim"))
                (assert (equal? called-args (list "123456789-123456789-123456789")))

                (set! call-order "")
                (guard (failure
                        ((string-contains failure "yourself") #t)
                        (#t (error failure)))
                    (give "Duckie" "to" "Bob"))
                (assert (equal? call-order ""))

                (guard (failure
                        ((string-contains failure "not a person") #t)
                        (#t (error failure)))
                    (give "Duckie" "to" "did:ma:world#other-duckie"))
                (assert (equal? call-order ""))
                "avatar-give-ok"
                "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "avatar-give-ok");
}

#[test]
fn production_libraries_compose_in_order() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!("{source}\n(on-event \":print\" (list \"hello\"))\n\"loaded\"");

    let (value, test_ctx) = eval(&source).unwrap();
    assert_eq!(value.display(), "loaded");
    assert_eq!(test_ctx.output.borrow().as_str(), "hello");
}

#[test]
fn unit_display_and_newline_route_to_host_output() {
    let source = r#"
        (display "hello")
        (newline)
        (write "world")
    "#;

    let (_, test_ctx) = eval(source).unwrap();
    assert_eq!(test_ctx.output.borrow().as_str(), "hello\n\"world\"");
}

#[test]
fn unit_dot_subtree_listing_returns_dot_paths() {
    let source = r#"
        (#.my.aliases.sky: "did:ma:sky")
        (#.my.aliases.ms: "did:ma:ms")
        (#.my.aliases)
    "#;

    let (value, _) = eval(source).unwrap();
    assert_eq!(value.display(), "(\".my.aliases.ms\" \".my.aliases.sky\")");
}

#[test]
fn unit_dot_alias_storage_feeds_target_resolution() {
    let source = r#"
        (#.my.aliases.sky: "did:ma:sky")
    "#;

    let (_, test_ctx) = eval(source).unwrap();
    assert_eq!(
        test_ctx.config.borrow().resolve_target("@sky#room"),
        Ok("did:ma:sky#room".to_string())
    );
}

#[test]
fn production_avatar_unequip_holds_inventory_and_clears_slot() {
    let source = ["stdlib", "runtime", "avatar", "events"]
        .into_iter()
        .map(|name| fs::read_to_string(format!("lib/{name}.zscheme")).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        r#"
                {source}

                (#.my.identity.did: "did:ma:me")
                (#.my.ctx.room: "did:ma:world#room")
                (define box
                    (make-map "actor" "did:ma:world#box" "kind" "container"
                              "parent" "did:ma:me" "name" "Box"))
                (define crate
                    (make-map "actor" "did:ma:world#crate" "kind" "container"
                              "parent" "did:ma:world#room" "name" "Crate"))
                (define lamp
                    (make-map "actor" "did:ma:world#lamp" "kind" "thing"
                              "parent" "did:ma:world#room" "name" "Lamp"))
                (set! last-room
                    (make-map "actor" "did:ma:world#room"
                              "children" (make-map "did:ma:world#crate" crate
                                                   "did:ma:world#lamp" lamp)))
                (define calls ())
                (define (smoke name thunk)
                    (guard (failure (#t (error (string-append name ": " failure))))
                        (thunk)))
                (define (actor-call actor method . args)
                    (set! calls (append calls (list (list actor method args))))
                    (cond ((equal? method "kind?") "/ma/container/0.0.1")
                          ((equal? method "contents?") ())
                          (else ())))

                ; box is the equipped inventory, parented to this avatar.
                (book-inventory! "did:ma:world#box" box)
                (assert (equal? (#.my.ctx.inv) "did:ma:world#box"))

                ; unequip is pure slot bookkeeping: no RPCs, the container moves
                ; to the hand, and the inventory slot is cleared.
                (set! calls ())
                (smoke "unequip" (lambda () (unequip)))
                (assert (equal? calls ()))
                (assert (not (my-inv-if-any)))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#box"))

                ; the now-held container drops like any other held item, and the
                ; old parent's confirmation frees the hand.
                (set! calls ())
                (smoke "drop" (lambda () (drop)))
                (let ((r (reverse calls)))
                    (assert (equal? (car r)
                        (list "did:ma:world#box" "set-parent"
                            (list "did:ma:world#room"))))
                    (assert (equal? (cadr r)
                        (list "did:ma:world#room" "drop"
                            (list "did:ma:world#box")))))
                (on-event ":parent" (list (make-map "actor" "did:ma:world#box"
                                                      "parent" "did:ma:world#room")))
                (assert (null? (hand-pool)))

                ; unequip refuses when nothing is equipped.
                (guard (e ((string-contains e "no inventory equipped") #t)
                          (#t (error (string-append "expected unequip refusal, got: " e))))
                    (unequip)
                    (error "unequip did not refuse"))

                ; an optional name must resolve to the equipped container.
                (book-inventory! "did:ma:world#box" box)
                (smoke "unequip by name" (lambda () (unequip "Box")))
                (assert (not (my-inv-if-any)))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#box"))
                (book-inventory! "did:ma:world#box" box)
                (guard (e ((string-contains e "is not your equipped inventory") #t)
                          (#t (error (string-append "expected name refusal, got: " e))))
                    (unequip "Crate")
                    (error "unequip did not refuse by name"))
                (assert (equal? (#.my.ctx.inv) "did:ma:world#box"))

                ; unequip with a full hand drops the held item first so the
                ; container always lands in a free hand.
                (on-event ":parent" (list (make-map "actor" "did:ma:world#lamp"
                                                      "parent" "did:ma:me")))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#lamp"))
                (set! calls ())
                (smoke "unequip full hand" (lambda () (unequip)))
                (let ((r (reverse calls)))
                    (assert (equal? (car r)
                        (list "did:ma:world#lamp" "set-parent"
                            (list "did:ma:world#room"))))
                    (assert (equal? (cadr r)
                        (list "did:ma:world#room" "drop"
                            (list "did:ma:world#lamp")))))
                (assert (not (my-inv-if-any)))
                (assert (equal? (entry-actor (car (hand-pool))) "did:ma:world#box"))
                "unequip-ok"
        "#
    );

    let (value, _) = eval(&source).unwrap();
    assert_eq!(value.display(), "unequip-ok");
}

#[test]
fn functional_scheme_programs_pass() {
    let mut paths: Vec<PathBuf> = fs::read_dir("tests")
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("zscheme"))
        .collect();

    let functional_dir = Path::new("tests/functional");
    if functional_dir.exists() {
        paths.extend(
            fs::read_dir(functional_dir)
                .unwrap()
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("zscheme")),
        );
    }

    paths.sort();
    assert!(
        !paths.is_empty(),
        "expected at least one functional .zscheme test"
    );

    for path in paths {
        eval_file(&path).unwrap_or_else(|err| panic!("{} failed: {err}", path.display()));
    }
}
