    use super::*;
    use sandbar_agent::waits::{Wait, WaitFigures, WaitKind};

    #[test]
    fn a_round_s_waits_join_its_row_apart_from_its_elapsed_and_a_clean_round_adds_nothing() {
        let clean = json!({"input": 1, "output": 2, "cached": 3, "requests": 3, "token_id": "tok-1"});
        let mut tokens = clean.clone();
        name_waits(&mut tokens, &WaitFigures::default());
        assert_eq!(tokens, clean, "a round that waited on nothing adds nothing");

        let mut waits = WaitFigures::default();
        waits.add(&Wait { kind: WaitKind::ThrottleWait, attempt: 1, waited_s: 2.0, answered_to: "http 429".into() });
        waits.add(&Wait { kind: WaitKind::ThrottleWait, attempt: 2, waited_s: 4.0004, answered_to: "http 429".into() });
        name_waits(&mut tokens, &waits);
        assert_eq!(tokens["wait_s"], 6.0);
        assert_eq!(tokens["waits"], json!({"throttle_wait": 2}));
        assert_eq!((tokens["input"].as_u64(), tokens["output"].as_u64(), tokens["cached"].as_u64(), tokens["requests"].as_u64()), (Some(1), Some(2), Some(3), Some(3)), "the tokens are where they were");
        assert_eq!(tokens["token_id"], "tok-1");
    }
