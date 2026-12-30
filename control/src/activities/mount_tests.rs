    use super::*;

    fn a_knowledge_checkout(dir: &Path) {
        std::fs::create_dir_all(dir.join("user/guide")).unwrap();
        std::fs::write(dir.join("sandbar.project"), "version = 1\nname = \"sandbar\"\n\n[[knowledges]]\nid = \"user\"\npath = \"user\"\n").unwrap();
    }

    #[test]
    fn a_host_run_reads_the_task_s_knowledge_worktree_beside_the_repository_under_test() {
        let d = crate::test_dir("mounts-user-documents");
        let task_dir = d.join("runs/t");
        let app = task_dir.join("t-app");
        let knowledge = task_dir.join("t-knowledge");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(task_dir.join("run")).unwrap();
        a_knowledge_checkout(&knowledge);
        let workspace = d.join("workspace");
        a_knowledge_checkout(&workspace.join("knowledge"));
        assert_eq!(
            user_documents_dirs(&app, &workspace.to_string_lossy()),
            vec![knowledge.clone()],
            "the task's own worktree that declares the user documents is the one beside the repository under test; the workspace's checkout is not presented as well, or a test could not tell the two apart"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_task_with_no_knowledge_worktree_gets_the_workspace_s_checkout_and_a_project_without_one_gets_nothing() {
        let d = crate::test_dir("mounts-user-documents-workspace");
        let task_dir = d.join("runs/t");
        let app = task_dir.join("t-app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(task_dir.join("run")).unwrap();
        let workspace = d.join("workspace");
        a_knowledge_checkout(&workspace.join("knowledge"));
        std::fs::create_dir_all(workspace.join("app")).unwrap();
        std::fs::create_dir_all(workspace.join("notes")).unwrap();
        std::fs::write(workspace.join("app/sandbar.project"), "version = 1\nname = \"app\"\n").unwrap();
        assert_eq!(
            user_documents_dirs(&app, &workspace.to_string_lossy()),
            vec![workspace.join("knowledge")],
            "a task that changed only its first repository still reads the user documents the project ships: the workspace's checkout of the repository that declares them, and no other directory of the workspace, which declares none"
        );
        assert_eq!(user_documents_dirs(&app, ""), Vec::<PathBuf>::new(), "a project with no user documents gets no directory beside its worktree");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_task_worktree_that_declares_the_user_documents_without_a_guide_is_still_the_one_read() {
        let d = crate::test_dir("mounts-user-documents-no-guide");
        let task_dir = d.join("runs/t");
        let app = task_dir.join("t-app");
        let knowledge = task_dir.join("t-knowledge");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(task_dir.join("run")).unwrap();
        std::fs::create_dir_all(knowledge.join("user")).unwrap();
        std::fs::write(knowledge.join("sandbar.project"), "version = 1\nname = \"sandbar\"\n\n[[knowledges]]\nid = \"user\"\npath = \"user\"\n").unwrap();
        let workspace = d.join("workspace");
        a_knowledge_checkout(&workspace.join("knowledge"));
        assert_eq!(
            user_documents_dirs(&app, &workspace.to_string_lossy()),
            vec![knowledge.clone()],
            "a task that removed the guide directory from its own knowledge worktree is measured against that worktree and fails, never against the workspace's copy"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_worktree_under_test_is_never_presented_a_second_time() {
        let d = crate::test_dir("mounts-user-documents-self");
        let knowledge = d.join("runs/t/t-knowledge");
        a_knowledge_checkout(&knowledge);
        std::fs::create_dir_all(d.join("runs/t/run")).unwrap();
        assert_eq!(
            user_documents_dirs(&knowledge, &d.to_string_lossy()),
            Vec::<PathBuf>::new(),
            "the repository under test is the worktree itself; presenting the workspace's checkout of it beside would put two copies of the user documents next to the run"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_host_run_links_the_workspace_s_user_documents_beside_the_worktree_and_takes_the_link_away() {
        let d = crate::test_dir("host-user-documents");
        let task_dir = d.join("runs/t");
        let app = task_dir.join("t-app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(task_dir.join("run")).unwrap();
        let workspace = d.join("workspace");
        let knowledge = workspace.join("knowledge");
        a_knowledge_checkout(&knowledge);
        let link = task_dir.join("knowledge");
        {
            let documents = UserDocumentsBeside::present(&app, &workspace.to_string_lossy());
            assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the workspace's checkout is linked beside the worktree under its own name");
            assert_eq!(std::fs::canonicalize(&link).unwrap(), std::fs::canonicalize(&knowledge).unwrap(), "the link reads the workspace's checkout");
            assert_eq!(directories_declaring_user_documents(Some(&task_dir)), vec![link.clone()], "exactly one directory beside the worktree declares the user documents: what the guide's tests measure");
            assert_eq!(documents.links, vec![link.clone()], "the run owns the link it made");
        }
        assert!(std::fs::symlink_metadata(&link).is_err(), "the link is gone when the run ends");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_host_run_presents_nothing_when_the_task_s_own_worktree_beside_the_repository_declares_the_user_documents() {
        let d = crate::test_dir("host-user-documents-own");
        let task_dir = d.join("runs/t");
        let app = task_dir.join("t-app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(task_dir.join("run")).unwrap();
        let knowledge = task_dir.join("t-knowledge");
        a_knowledge_checkout(&knowledge);
        let workspace = d.join("workspace");
        a_knowledge_checkout(&workspace.join("knowledge"));
        let documents = UserDocumentsBeside::present(&app, &workspace.to_string_lossy());
        assert!(documents.links.is_empty(), "the task's own worktree beside the repository is already there; the workspace's checkout is not presented as well, or a test could not tell the two apart");
        assert!(std::fs::symlink_metadata(task_dir.join("knowledge")).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_measured_tree_is_given_the_measured_tree_beside_it_that_declares_the_user_documents_never_a_developer_s_worktree() {
        let d = crate::test_dir("mounts-user-documents-measured");
        let task_dir = d.join("runs/t");
        let app = task_dir.join("t-app");
        let knowledge = task_dir.join("t-knowledge");
        std::fs::create_dir_all(&app).unwrap();
        a_knowledge_checkout(&knowledge);
        let measured_app = measured::measured_tree_dir(&task_dir, "t", "app");
        let measured_knowledge = measured::measured_tree_dir(&task_dir, "t", "knowledge");
        std::fs::create_dir_all(&measured_app).unwrap();
        a_knowledge_checkout(&measured_knowledge);
        let workspace = d.join("workspace");
        a_knowledge_checkout(&workspace.join("knowledge"));
        let ws = workspace.to_string_lossy();
        assert_eq!(
            user_documents_dirs(&measured_app, &ws),
            vec![measured_knowledge.clone()],
            "a verification on a measured tree reads the measured trees beside it and nothing else: one copy of the user documents, the control plane's commit of them, where two copies made the guide's tests refuse to choose"
        );
        assert_eq!(
            user_documents_dirs(&app, &ws),
            vec![knowledge.clone()],
            "a verification on the developer's worktree reads the task's knowledge worktree beside it, and not the measured trees: one copy, as before"
        );
        let documents = UserDocumentsBeside::present(&measured_app, &ws);
        assert!(documents.links.is_empty(), "a host run on the measured tree presents nothing more beside it: the tree that declares the user documents is already there");
        drop(documents);
        std::fs::remove_dir_all(&measured_knowledge).unwrap();
        let link = measured_app.parent().unwrap().join("knowledge");
        let documents = UserDocumentsBeside::present(&measured_app, &ws);
        assert_eq!(documents.links, vec![link.clone()], "a host run on a measured tree with no knowledge repository in the task is given the workspace's checkout beside the tree, in the directory of the measured trees");
        assert_eq!(std::fs::canonicalize(&link).unwrap(), std::fs::canonicalize(workspace.join("knowledge")).unwrap(), "the link reads the workspace's checkout");
        drop(documents);
        assert!(std::fs::symlink_metadata(&link).is_err(), "and the link is gone when the run ends");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_host_run_never_replaces_a_directory_beside_the_worktree() {
        let d = crate::test_dir("host-user-documents-taken");
        let task_dir = d.join("runs/t");
        let app = task_dir.join("t-app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(task_dir.join("run")).unwrap();
        let taken = task_dir.join("knowledge");
        std::fs::create_dir_all(&taken).unwrap();
        std::fs::write(taken.join("keep"), "x").unwrap();
        let workspace = d.join("workspace");
        a_knowledge_checkout(&workspace.join("knowledge"));
        let documents = UserDocumentsBeside::present(&app, &workspace.to_string_lossy());
        assert_eq!(documents.links, vec![task_dir.join("knowledge-2")], "a directory that is already there is left alone and the user documents are presented under another name");
        assert!(taken.join("keep").is_file(), "nothing of the directory that was already there is touched");
        assert_eq!(directories_declaring_user_documents(Some(&task_dir)), vec![task_dir.join("knowledge-2")]);
        drop(documents);
        assert!(std::fs::symlink_metadata(task_dir.join("knowledge-2")).is_err());
        assert!(taken.join("keep").is_file());
        let _ = std::fs::remove_dir_all(d);
    }
