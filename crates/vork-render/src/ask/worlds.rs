//! World ownership and clock crossings for a canvas reader's revision.
use super::{CpuScene, ScreenPlacement};
use crate::{canvas::Document, footage::Opened, import::identity};
use anyhow::{Result, ensure};
use std::{
    cell::OnceCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};
use vork_scene::Scene;
use vork_time::Request;

pub(super) struct Worlds {
    worlds: Vec<World>,
    base: PathBuf,
    opened: Opened,
}

struct World {
    root: usize,
    scene: Arc<Scene>,
    cpu: OnceCell<CpuScene>,
    through: Option<ThroughCanvas>,
}

struct ThroughCanvas {
    parent: usize,
    pictures: Rc<Vec<String>>,
    node: Rc<str>,
    canvas: Rc<Document>,
    world: String,
}

impl Worlds {
    pub(super) fn new(document: &Document, base: &Path, opened: &Opened) -> Result<Self> {
        let mut worlds = Self {
            worlds: Vec::new(),
            base: base.to_owned(),
            opened: opened.clone(),
        };
        for (root, scene) in document.worlds() {
            worlds.add(root, scene, None)?;
        }
        Ok(worlds)
    }

    fn add(&mut self, root: usize, scene: &Scene, through: Option<ThroughCanvas>) -> Result<()> {
        let parent = self.worlds.len();
        self.worlds.push(World {
            root,
            scene: Arc::new(scene.without_compositions()?.into_owned()),
            cpu: OnceCell::new(),
            through,
        });
        let pictures = scene.canvas_pictures();
        for part in scene.composition_parts() {
            let mut aliases = pictures
                .iter()
                .filter(|(_, node)| *node == part.name)
                .map(|&(image, _)| image);
            let Some(image) = aliases.next() else {
                continue;
            };
            let size = scene.images[image].render.as_ref().unwrap().resolution;
            let canvas = scene.composition_scene(&part.name, size)?;
            if canvas.composition_parts().is_empty() {
                continue;
            }
            // Prepare the renderer's clock tree without opening any canvas paints.
            let clock = Rc::new(Document::new_with_paints(
                &canvas,
                &self.base,
                Some(&Default::default()),
                &self.opened,
            )?);
            let pictures = Rc::new(
                std::iter::once(image)
                    .chain(aliases)
                    .map(str::to_owned)
                    .collect(),
            );
            let node: Rc<str> = Rc::from(part.name.as_str());
            for world in canvas.composition_parts() {
                let inside = canvas.world_part(&world.name, clock.capture_size(&canvas))?;
                self.add(
                    root,
                    &inside,
                    Some(ThroughCanvas {
                        parent,
                        pictures: Rc::clone(&pictures),
                        node: Rc::clone(&node),
                        canvas: Rc::clone(&clock),
                        world: world.name.clone(),
                    }),
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn owner(&self, name: &str) -> Result<Option<usize>> {
        let mut found = None;
        for (owner, world) in self.worlds.iter().enumerate() {
            if world.cpu.get().is_none() {
                // Namespace checks avoid opening unrelated assets. Only the
                // expanded scene decides whether the requested name exists.
                let mut index = 0;
                let mut candidate = false;
                world.scene.visit_space_nodes(|node, _| {
                    candidate |= node.name == name
                        || matches!(node.kind, vork_scene::NodeKind::Asset { .. })
                            && identity::in_scene_namespace(
                                name,
                                &identity::scene_prefix(&node.name, index),
                            );
                    index += 1;
                });
                if !candidate {
                    continue;
                }
            }
            if self.cpu(owner)?.node_indices(name).next().is_some() {
                ensure!(
                    found.replace(owner).is_none(),
                    "ask: node {name:?} must name exactly one node"
                );
            }
        }
        Ok(found)
    }

    pub(super) fn cpu(&self, owner: usize) -> Result<&CpuScene> {
        let world = &self.worlds[owner];
        if let Some(cpu) = world.cpu.get() {
            return Ok(cpu);
        }
        let cpu = CpuScene::new(world.scene.clone(), &self.base, self.opened.clone(), None)?;
        Ok(world.cpu.get_or_init(|| cpu))
    }

    pub(super) fn at(
        &self,
        owner: usize,
        document: &Document,
        request: &Request,
        screen: bool,
    ) -> Result<Option<(Request, Option<ScreenPlacement>)>> {
        let world = &self.worlds[owner];
        let Some(through) = &world.through else {
            return document.world_read_at(world.root, request, screen);
        };
        ensure!(
            !screen,
            "ask: screen crosses canvas {:?} used as a 3D texture; it has no unique screen placement",
            through.node
        );
        let Some((parent_time, _)) = self.at(through.parent, document, request, false)? else {
            return Ok(None);
        };
        // A clock crossing needs the enclosing world's animation samples, not its pose.
        let parent = self.cpu(through.parent)?;
        let node = parent.node(&through.node)?;
        let mut samples = parent.animation.samples();
        parent
            .animation
            .sample_request_into(parent_time.numeric()?, &parent_time, &mut samples)?;
        let instant = parent.animation.sampled_scene(&samples, &parent_time)?;
        let mut times = through.pictures.iter().map(|name| {
            parent
                .animation
                .canvas_picture_instant(&samples, instant, name, node)
        });
        let time = times.next().unwrap()?;
        for other in times {
            ensure!(
                time == other?,
                "ask: pictures of canvas {:?} have different local times",
                through.node
            );
        }
        let Some(time) = time else { return Ok(None) };
        Ok(through
            .canvas
            .node_instant(&through.world, &Request::Exact(time))?
            .map(|time| (time, None)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::{
        Reader,
        evaluation::{CPU_POSES, CPU_SCENES},
    };
    use serde_json::json;

    #[test]
    fn world_poses_are_shared_per_exact_instant_and_inputs_per_revision() -> Result<()> {
        let base = Path::new(".");
        let scene = crate::test_scene(
            json!({
                "version":2, "composition":{"space":"2d"},
                "nodes":[{"name":"world","composition":{"space":"3d"},"children":[
                    {"type":"camera","name":"cam","translation":[0,0,5]},
                    {"type":"mesh","name":"box","geometry":{"std":"box","size":[1,1,1]}}
                ]}]
            }),
            base,
        )?;
        let reader = Reader::new(Arc::new(scene), base, Opened::default(), None);
        let poses = || CPU_POSES.with(std::cell::Cell::get);
        let inputs = || CPU_SCENES.with(std::cell::Cell::get);
        let (before, decoded) = (poses(), inputs());
        reader.ask(
            &json!([
                {"node":"box","read":"transform","at":[0,"1/2"]},
                {"node":"box","read":"bounds","at":[0,0.5]},
                {"node":"box","read":"screen","at":0},
                {"node":"box","read":"rig","at":0}
            ]),
            None,
        )?;
        assert_eq!((poses() - before, inputs() - decoded), (2, 1));
        reader.ask(&json!([{"node":"box","read":"transform","at":0}]), None)?;
        assert_eq!((poses() - before, inputs() - decoded), (3, 1));
        Ok(())
    }
}
