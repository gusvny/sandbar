    use super::*;

    #[test]
    fn the_task_tools_have_the_names_and_arguments_the_session_rules_name() {
        let tools = task_tools(ctx());
        let labels: Vec<&str> = tools.iter().map(|t| t.label()).collect();
        assert_eq!(labels, vec!["open_task", "list_tasks", "show_task", "task_jira"]);
        let open = tools[0].schema();
        assert_eq!(open.name, "open_task");
        assert!(open.parameters.as_value()["properties"]["title"].is_object());
        assert_eq!(open.parameters.as_value()["required"], json!(["title", "description"]));
        assert_eq!(tools[2].schema().parameters.as_value()["required"], json!(["id"]));
    }

    #[test]
    fn opening_a_task_refuses_an_empty_title_or_description_like_the_http_endpoint() {
        let tools = task_tools(ctx());
        let e = call(&tools[0], json!({"title": "  ", "description": "do it"})).unwrap_err().to_string();
        assert!(e.contains("title is required"), "{e}");
        let e = call(&tools[0], json!({"title": "Fix it", "description": "   "})).unwrap_err().to_string();
        assert!(e.contains("task-refused") && e.contains("description must not be empty for workflow quickdev"), "{e}");
        let ok = call(&tools[0], json!({"title": "Fix it", "description": "do it"})).unwrap();
        assert_eq!(ok.details["id"], "251202-tAsk");
    }

    #[test]
    fn listing_and_showing_tasks_surface_their_refusals() {
        let tools = task_tools(ctx());
        let listed = call(&tools[1], json!({})).unwrap();
        assert_eq!(listed.details[0]["id"], "251202-tAsk");
        let shown = call(&tools[2], json!({"id": "251202-tAsk"})).unwrap();
        assert_eq!(shown.details["state"], "running");
        let e = call(&tools[2], json!({"id": "missing"})).unwrap_err().to_string();
        assert!(e.contains("task-not-found") && e.contains("missing"), "{e}");
    }
