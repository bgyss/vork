    use super::*;
    fn eval(name: &str, parent: Option<usize>) -> EvalNode {
        let node: Node = vork_scene::v2::from_test_value(json!({"type":"node","name":name})).unwrap();
        EvalNode { camera: None,
            node,
            parent,
            world: Mat4::IDENTITY,
            dynamic: false,
            embedded: None,
        }
    }
    fn asset_node(overrides: serde_json::Value) -> Result<EvalNode> {
        Ok(EvalNode { camera: None,
            node: vork_scene::v2::from_test_value(json!({"type":"asset","name":"asset","file":"a.glb","nodes":overrides}))?,
            parent: None,
            world: Mat4::IDENTITY,
            dynamic: false,
            embedded: None,
        })
    }
    /// The imported visibility mask of the node at `path` (root first) under
    /// an asset node with `overrides`.
    fn imported_visibility_mask(overrides: serde_json::Value, path: &[(usize, &str)]) -> Result<u32> {
        let nodes = vec![asset_node(overrides)?];
        let mut links = crate::lights::links::Links::new(&nodes)?;
        let path: crate::import::NodePath = path.iter().map(|(index, name)| (*index, (*name).to_owned())).collect();
        Ok(ImportedNodes::default().resolve(0, &nodes[0].node, &path, &mut links)?.visibility)
    }
    fn no_overrides() -> ImportedNode {
        ImportedNode { visibility: constants::RAY_VISIBILITY_ALL, id: None, groups: 0 }
    }
    #[test]
    fn imported_masks_keep_siblings_independent_after_grouping() -> Result<()> {
        let overrides = json!({
            "Wheel":{"visible_camera":false},
            "#3":{"visible_glossy":false}
        });
        let wheel = imported_visibility_mask(overrides.clone(), &[(0, "Car"), (2, "Wheel")])?;
        let body = imported_visibility_mask(overrides.clone(), &[(0, "Car"), (3, "Body")])?;
        assert_eq!(wheel & constants::RAY_CAMERA, 0);
        assert_ne!(wheel & constants::RAY_SPECULAR, 0);
        assert_ne!(body & constants::RAY_CAMERA, 0);
        assert_eq!(body & constants::RAY_SPECULAR, 0);
        assert_eq!(imported_visibility_mask(overrides, &[(4, "Other")])?, constants::RAY_VISIBILITY_ALL);
        Ok(())
    }

    /// The installed preorder of an authored tree.
    fn installed(input: &::vork_scene::v2::Scene) -> Vec<EvalNode> {
        fn visit(nodes: &[Node], parent: Option<usize>, out: &mut Vec<EvalNode>) {
            for node in nodes {
                let index = out.len();
                out.push(EvalNode { camera: None,
                    node: node.without_children(),
                    parent,
                    world: Mat4::IDENTITY,
                    dynamic: false,
                    embedded: None,
                });
                visit(&node.children, Some(index), out);
            }
        }
        let mut out = Vec::new();
        visit(&input.nodes, None, &mut out);
        out
    }
    #[test]
    fn immutable_point_ids_are_unique_for_inline_and_file_buffers() -> Result<()> {
        let directory=std::env::temp_dir().join(format!("vork-point-ids-{}",std::process::id()));
        std::fs::create_dir_all(&directory)?;
        std::fs::write(directory.join("ids.bin"),bytemuck::cast_slice(&[7u32,7]))?;
        for ids in [json!({"type":"u32","data":[7,7]}),json!({"type":"u32","file":"ids.bin","count":2})] {
            let mut value=json!({"version":2,"nodes":[{"type":"camera"}],"buffers":{
                "p":{"type":"vec3","data":[[0,0,0],[1,0,0]]},"w":{"type":"f32","data":[1,1]},"ids":ids},
                "geometry":{"points":{"topology":"points","attributes":{"POSITION":"p"},"widths":"w","ids":"ids"}}});
            let scene=crate::test_scene(value.clone(),&directory)?;
            let error=SceneBuffers::decode(&scene,&directory).err().context("duplicate immutable point IDs admitted")?;
            assert!(format!("{error:#}").contains("duplicate point identity 7"));
            value["buffers"]["ids"]=json!({"type":"u32","data":[7,8]});
            SceneBuffers::decode(&crate::test_scene(value,&directory)?,&directory)?;
        }
        std::fs::remove_dir_all(&directory)?;
        Ok(())
    }

    #[test]
    fn immutable_instance_ids_reject_duplicates_but_allow_the_full_u32_range() -> Result<()> {
        let mut value = json!({"version":2,"nodes":[{"type":"camera"},{"type":"mesh","geometry":"g",
            "instances":{"ids":"ids"}}],"geometry":{"g":{"attributes":{"POSITION":"p"}}},
            "buffers":{"p":{"type":"vec3","data":[[0,0,0],[1,0,0],[0,1,0]]},
                       "ids":{"type":"u32","data":[0,u32::MAX]}}});
        let decode = |value| {
            let scene = crate::test_scene(value, Path::new("."))?;
            SceneBuffers::decode(&scene, Path::new("."))
        };
        decode(value.clone())?;
        value["buffers"]["ids"]["data"] = json!([u32::MAX,u32::MAX]);
        let error = decode(value).err().context("duplicate instance ID admitted")?;
        assert!(format!("{error:#}").contains("duplicate instance identity 4294967295"));
        Ok(())
    }

    fn attributes(ids: Vec<u32>, transforms: usize) -> SceneBuffers {
        let mut data = vork_std::modelling::Named::default();
        data.insert(
            "ids".into(),
            AttributeData {
                element_type: ::vork_scene::v2::BufferType::U32,
                width: 1,
                words: ids.into(),
            },
        );
        data.insert(
            "transforms".into(),
            AttributeData {
                element_type: ::vork_scene::v2::BufferType::Vec3,
                width: 3,
                words: vec![0; transforms * 3].into(),
            },
        );
        SceneBuffers { data, grids: Default::default() }
    }
    #[test]
    fn visibility_is_anded_through_the_installed_parent_chain() {
        let mut parent = eval("parent", None);
        parent.node.visibility.camera = false;
        parent.node.visibility.glossy = false;
        let mut child = eval("child", Some(0));
        child.node.visibility.shadow = false;
        let mask = node_visibility_mask(&vec![parent, child], 1);
        assert_eq!(mask & constants::RAY_CAMERA, 0);
        assert_eq!(mask & constants::RAY_SPECULAR, 0);
        assert_eq!(mask & constants::RAY_SHADOW, 0);
        assert_ne!(mask & constants::RAY_DIFFUSE, 0);
    }
    #[test]
    fn hidden_nodes_and_imported_ancestors_disable_every_ray() -> Result<()> {
        let mut parent = eval("parent", None);
        parent.node.visibility.visible = false;
        let child = eval("child", Some(0));
        assert_eq!(node_visibility_mask(&vec![parent, child], 1), 0);
        let overrides = json!({"Car":{"visible":false}});
        assert_eq!(imported_visibility_mask(overrides.clone(), &[(0,"Car"),(1,"Wheel")])?,0);
        assert_eq!(imported_visibility_mask(overrides, &[(2,"Other")])?,constants::RAY_VISIBILITY_ALL);
        Ok(())
    }
    #[test]
    fn only_explicit_ids_are_inherited_by_unnamed_meshes() -> Result<()> {
        for explicit in [None, Some(7)] {
            let input = vork_scene::v2::from_test_value(json!({"version":2,"nodes":[{
                "type":"node","name":"props","pass_index":explicit,"children":[
                    {"type":"mesh","geometry":"g"},{"type":"mesh","geometry":"g"}]}]}))?;
            let nodes = installed(&input);
            let attrs = attributes(vec![], 0);
            let mut ids = SegmentationIds::new(&input, &attrs)?;
            let a = ids.prepare(1, &Default::default(), &no_overrides(), &nodes, &attrs)?.instance(None)?;
            let b = ids.prepare(2, &Default::default(), &no_overrides(), &nodes, &attrs)?.instance(None)?;
            if explicit.is_some() {
                assert_eq!((a, b), (7, 7));
            } else {
                assert_eq!((a, b), (1, 2));
            }
        }
        Ok(())
    }

    #[test]
    fn imported_mesh_nodes_get_distinct_automatic_ids_but_share_primitive_ids() -> Result<()> {
        let input = vork_scene::v2::from_test_value(
            json!({"version":2,"nodes":[{"type":"asset","name":"car","file":"car.glb"}]}),
        )?;
        let nodes = installed(&input);
        let attrs = attributes(vec![], 0);
        let mut ids = SegmentationIds::new(&input, &attrs)?;
        for (index, expected) in [(3, 1), (4, 2), (3, 1)] {
            assert_eq!(
                ids.prepare(0, &[(index, format!("mesh{index}"))].into_iter().collect(), &no_overrides(), &nodes, &attrs)?
                    .instance(None)?,
                expected
            );
        }
        let metadata = ids.metadata();
        assert_eq!(metadata[0]["gltf_node_index"], 3);
        assert_eq!(metadata[1]["gltf_node_index"], 4);
        Ok(())
    }

    #[test]
    fn reserves_explicit_ids_and_reports_the_matched_imported_ancestor() -> Result<()> {
        let input = vork_scene::v2::from_test_value(
            json!({"version":2,"nodes":[{"type":"node","name":"parent","children":[{"type":"asset","name":"car","file":"car.glb","nodes":{"#3":{"pass_index":7}}}],"pass_index":1}]}),
        )?;
        let nodes = installed(&input);
        let none = attributes(vec![], 0);
        let mut ids = SegmentationIds::new(&input, &none)?;
        assert_eq!(ids.automatic(0, None, &nodes)?, 2);
        assert_eq!(ids.automatic(0, None, &nodes)?, 2);
        let path: crate::import::NodePath = [(3, "Car".into()), (4, "Wheel".into())].into_iter().collect();
        let mut links = crate::lights::links::Links::new(&nodes)?;
        let inherited = ImportedNodes::default().resolve(1, &nodes[1].node, &path, &mut links)?;
        let draw = ids.prepare(1, &path, &inherited, &nodes, &none)?;
        assert_eq!(draw.instance(None)?, 7);
        let metadata = ids.metadata();
        assert_eq!(metadata[0]["gltf_node_name"], "Car");
        assert_eq!(metadata[0]["gltf_node_index"], 3);
        Ok(())
    }
    #[test]
    fn exhausted_ids_name_the_count_and_subtree() -> Result<()> {
        let input = vork_scene::v2::from_test_value(
            json!({"version":2,"nodes":[{"type":"asset","name":"trees","file":"trees.glb"}]}),
        )?;
        let nodes = installed(&input);
        let none = attributes(vec![], 0);
        let mut ids = SegmentationIds::new(&input, &none)?;
        ids.reserved.extend(MIN_OBJECT_ID..=MAX_OBJECT_ID);
        let imported = (7, "branches".to_owned());
        let error = ids.automatic(0, Some(&imported), &nodes).unwrap_err().to_string();
        for expected in ["65536", "65535", "trees", "branches", "instances", "pass_index"] {
            assert!(error.contains(expected), "{error}");
        }
        Ok(())
    }

    #[test]
    fn class_label_metadata_is_per_id_and_instance_ids_override_subtree_ids() -> Result<()> {
        let input = vork_scene::v2::from_test_value(
            json!({"version":2,"nodes":[{"type":"mesh","name":"scatter","geometry":"g","instances":{"attributes":{"TRANSLATION":"transforms","pass_index":"ids"}},"pass_index":8}]}),
        )?;
        let attrs = attributes(vec![77; 100], 100);
        let nodes = installed(&input);
        let mut ids = SegmentationIds::new(&input, &attrs)?;
        for _ in 0..2 {
            let draw = ids.prepare(0, &Default::default(), &no_overrides(), &nodes, &attrs)?;
            for index in 0..100 {
                assert_eq!(draw.instance(Some(index))?, 77);
            }
        }
        let metadata = ids.metadata();
        assert_eq!(metadata.len(), 1);
        assert_eq!(metadata[0]["instance_count"], 100);
        assert!(metadata[0].get("owners").is_none());
        Ok(())
    }
    #[test]
    fn rejects_background_id_and_mismatched_instance_ids() -> Result<()> {
        for node in [
            json!({"type":"node","pass_index":0}),
            json!({"type":"asset","file":"x.glb","nodes":{"#0":{"pass_index":0}}}),
        ] {
            let input = vork_scene::v2::from_test_value(json!({"version":2,"nodes":[node]}))?;
            assert!(SegmentationIds::new(&input, &attributes(vec![], 0)).is_err());
        }
        let input = vork_scene::v2::from_test_value(
            json!({"version":2,"nodes":[{"type":"mesh","geometry":"g","instances":{"attributes":{"TRANSLATION":"transforms","pass_index":"ids"}}}]}),
        )?;
        assert!(SegmentationIds::new(&input, &attributes(vec![2, 3], 1)).is_err());
        assert!(SegmentationIds::new(&input, &attributes(vec![0], 1)).is_err());
        Ok(())
    }
    /// Audits 366-10 and 379-4: a chain of nested imported meshes under an
    /// asset node resolves each draw's visibility, segmentation ID and
    /// light-link groups in a bounded number of ancestry steps, with or without
    /// overrides. Resolving them per draw walked every draw's whole ancestry:
    /// 450,015,000 link visits per pass at 30,000 nodes once any override
    /// existed. Sparse overrides at the root and halfway down must reach every
    /// descendant and nothing above them.
    #[test]
    fn deep_imported_chains_resolve_overrides_once_per_node() -> Result<()> {
        for depth in [3_000usize, 30_000] {
            let half = depth / 2;
            for sparse in [false, true] {
                let overrides = if sparse {
                    json!({
                        "#0":{"visible_glossy":false,"light_link_tags":["top"]},
                        format!("#{half}"):{"visible_camera":false,"pass_index":9,"light_link_tags":["low"]},
                    })
                } else {
                    json!({})
                };
                let nodes = vec![asset_node(overrides)?];
                let input = vork_scene::v2::from_test_value(json!({"version":2,"nodes":[nodes[0].node.clone()]}))?;
                let attrs = attributes(vec![], 0);
                let mut ids = SegmentationIds::new(&input, &attrs)?;
                let mut links = crate::lights::links::Links::new(&nodes)?;
                let mut imported = ImportedNodes::default();
                let visits = || crate::import::LINK_VISITS.with(std::cell::Cell::get);
                let before = visits();
                let mut path = crate::import::NodePath::default();
                for index in 0..depth {
                    path = path.child(index, String::new());
                    let node = imported.resolve(0, &nodes[0].node, &path, &mut links)?;
                    let id = ids.prepare(0, &path, &node, &nodes, &attrs)?.instance(None)?;
                    if !sparse {
                        assert_eq!(node.visibility, constants::RAY_VISIBILITY_ALL);
                        continue;
                    }
                    let below = index >= half;
                    assert_eq!(node.visibility & constants::RAY_SPECULAR, 0, "node {index}");
                    assert_eq!(node.visibility & constants::RAY_CAMERA == 0, below, "node {index}");
                    assert_ne!(node.visibility & constants::RAY_DIFFUSE, 0, "node {index}");
                    assert!(links.contains(node.groups, "top"), "node {index}");
                    assert_eq!(links.contains(node.groups, "low"), below, "node {index}");
                    assert_eq!(id == 9, below, "node {index}");
                }
                let walked = visits() - before;
                eprintln!("depth {depth} sparse {sparse}: {walked} ancestry links walked");
                assert!(walked <= 2 * depth as u64, "{walked} ancestry links walked for {depth} draws (sparse {sparse})");
                if sparse {
                    let metadata = ids.metadata();
                    let explicit = metadata.iter().find(|m| m["pass_index"] == 9).context("explicit ID metadata")?;
                    assert_eq!(explicit["gltf_node_index"], half);
                }
            }
        }
        Ok(())
    }
