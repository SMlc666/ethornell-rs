//! Native scene presentation and global movie samples have separate producers.
//! Tayutama sub_48EF80 installs DCTraditionalVR; sub_45B860 presents each
//! delivered sample directly, while sub_461450 excludes ordinary scene drawing
//! during global playback. DCVideoImageSender (sub_45BD00) only updates a
//! bitmap and posts its event, so bitmap movies do not bypass Graph90:01.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MovieStamp {
    handle: i32,
    revision: Option<u64>,
    size: (i32, i32),
    canvas: (i32, i32),
}

/// Some portable producers (notably text reveal and bitmap animation)
/// mutate visible state without an explicit Graph90:00. Compare the inputs
/// to composition, never the pixels of a newly rendered frame.
#[derive(PartialEq)]
struct SceneStamp {
    canvas: (i32, i32),
    images: Vec<(RuntimeGraphDrawItem, Option<u64>)>,
    // BackML's owner marker is not a derived image. Its actual ordered
    // render receipts and immutable source revisions decide dirty/idle.
    backml: Vec<BackMlStamp>,
    perspective: Vec<PerspectiveStamp>,
    mode1:Vec<Mode1Stamp>,
    fixed16_filters:Vec<(i32,Vec<(i32,i32)>)>,
    mode3:Vec<(native_sprite_mask::NativeSpriteMaskDraw,u64)>,
    plain_aux:Vec<PlainAuxStamp>,
    fixed16_dual:Vec<(i32,native_projected_source::HostProjectedDual,u64)>,
    current_prefix_effects: Vec<native_effector::CurrentPrefixEffectStamp>,
    text: Vec<TextStamp>,
    masks: Vec<(i32, i32, Vec<(i32, i32)>)>,
}

#[derive(PartialEq)]
struct PlainAuxStamp {
    owner: i32,
    resource: Option<i32>,
    generation: Option<u64>,
    image: Option<(String,RuntimeClipRect,u64)>,
}

#[derive(PartialEq)]
struct PerspectiveStamp{
    owner:i32,
    row_revision:u64,
    source_format:i32,
    level:u32,
    extent:[u32;2],
    deformation:Option<([u32;2],u64)>,
    source_mix:Option<(String,u64,u16)>,
    source_mix_profile:Option<native_projected_source::HostProjectedDualProfile>,
    color_filters:Vec<(i32,i32)>,
}

#[derive(PartialEq)]
struct Mode1Stamp{
    owner:i32,
    secondary:Option<(String,RuntimeClipRect,u64)>,
    mix:i32,
    source_generations:Option<[u64;2]>,
    profile:Option<native_projected_source::HostProjectedDualProfile>,
    profile_generation:Option<u64>,
    color_filters:Vec<(i32,i32)>,
}
#[derive(PartialEq)]
struct BackMlStamp {
    owner:i32,
    layers:Option<(bool,Vec<(native_backml::NativeBackMlLayer,Option<u64>)>)>,
}

#[derive(PartialEq)]
struct TextStamp {
    node: RuntimeTextNode,
    clip: Option<RuntimeClipRect>,
    shadow: snapshot::TextNodeShadow,
    layout: text::RuntimeFormattedTextLayout,
    transform: Option<native_graph_sys91::Graph91FontTransform>,
}

impl SceneStamp {
    fn capture(api: &RuntimeTraceApi) -> Self {
        let mut items = api.graph_output_draw_items();
        items.extend(api.native_control_draw_items());
        let mut masks = Vec::new();
        for (&id, surface) in &api.graph_surfaces {
            if let Some(item) = snapshot::window_text_bitmap_item(api, id, false) {
                items.push(item);
            }
            if surface.punch_items {
                masks.push((
                    id,
                    surface.punch_items_mask_parameter,
                    api.window_selection_overlays(id).collect(),
                ));
            }
        }
        let backml=if api.native_host_plan_enabled{
            items.iter().filter_map(|item|{
                let owner=item.owner_object?;
                if api.display_tree.kind(owner)!=Some(NativeDisplayKind::BackMl){return None;}
                let layers=api.native_backml_layers(owner,[api.screen_width as u32,api.screen_height as u32],[0,0]).map(|layers|
                    (layers.clear_base,layers.layers.into_iter().map(|layer|{
                        let revision=api.graph_images.contains_key(&layer.key).then(||api.graph_image_revision(&layer.key));
                        (layer,revision)
                    }).collect()));
                Some(BackMlStamp{owner,layers})
            }).collect()
        }else{Vec::new()};
        let perspective=items.iter().filter_map(|item|{
            let owner=item.owner_object?;
            let receipt=api.native_mode6_draw(item)?;
            Some(PerspectiveStamp{owner,row_revision:receipt.row_revision,source_format:receipt.source_format,
                level:receipt.level,extent:receipt.extent,deformation:receipt.deformation,source_mix:receipt.source_mix.clone(),source_mix_profile:receipt.source_mix_profile,
                color_filters:api.native_sprite_color_filters(owner)})
        }).collect();
        let mode1=items.iter().filter_map(|item|{
            let owner=item.owner_object?;
            if !api.native_host_plan_enabled||!api.native_mode1_route(owner){return None;}
            let transition=api.native_mode1_render_transition(owner)?;
            let secondary=api.resource_image_region(transition.secondary_resource).map(|(key,region)|
                (key.to_owned(),region,api.graph_image_revision(key)));
            // The primary draw item alone cannot determine an ordinary
            // cached/direct two-role scene. Include real secondary/mix
            // and active coefficients even if the strict source is invalid.
            Some(Mode1Stamp{owner,secondary,mix:transition.alpha_multiplier,
                source_generations:transition.native_generations,profile:transition.native_dual_profile,
                profile_generation:transition.native_dual_profile.filter(|profile|profile.source_format()==2).map(|_|
                    api.graph_image_revision(perspective_blit::NATIVE_RCP_TEXTURE)),
                color_filters:api.native_sprite_color_filters(owner)})
        }).collect();
        let fixed16_filters=items.iter().filter_map(|item|{
            let owner=item.owner_object?;
            // Even an unqualified active filter is a real changed native
            // scene input. It must reach the strict plan refusal instead
            // of being silently classified as a quiet frame.
            if !api.native_host_plan_enabled||api.native_mode1_route(owner)||!matches!(api.graph90_sprite_mode(owner),Some(0|2|3|5)){return None;}
            let filters=api.native_sprite_color_filters(owner);
            (!filters.is_empty()).then_some((owner,filters))
        }).collect();
        let mode3=items.iter().filter_map(|item|{
            let mask=api.native_sprite_mask_draw(item)?;
            let key=format!("runtime:sprite-mask-source:{}",mask.owner);
            Some((mask,api.graph_image_revision(&key)))
        }).collect();
        let plain_aux=items.iter().filter_map(|item|{
            let owner=item.owner_object?;if !api.current_plain_aux_route(owner){return None;}
            let props=api.graph_object_properties.get(&owner)?;
            let image=props.aux_resource.and_then(|id|api.resource_image_region(id)
                .map(|(key,region)|(key.to_owned(),region,api.graph_image_revision(key))));
            Some(PlainAuxStamp{owner,resource:props.aux_resource,generation:props.aux_native_generation,image})
        }).collect();
        let fixed16_dual=items.iter().filter_map(|item|{
            let owner=item.owner_object?;
            let (receipt,_,_)=api.graph_mode5_render_states.get(&owner)?.native_dual?;
            let key=format!("runtime:sprite-mode5-dual:{owner}:secondary");
            Some((owner,receipt,api.graph_image_revision(&key)))
        }).collect();
        let mut current_prefix_effects=Vec::new();
        let images = items
            .into_iter()
            .map(|item| {
                let revision=if let Some(receipt)=api.native_effector_current_prefix_stamp(&item){
                    // Main target operators own state and the real preceding
                    // GPU pixels, never the obsolete CPU effect plane.
                    current_prefix_effects.push(receipt);
                    None
                }else{
                    api.graph_images.contains_key(&item.key).then(||api.graph_image_revision(&item.key))
                };
                (item, revision)
            })
            .collect();
        let mut text = Vec::new();
        for (&id, node) in &api.text_nodes {
            for run in api.presentation_text_nodes(id, node) {
                if !api.should_draw_text_node(&run) {
                    continue;
                }
                let mut node = run.into_owned();
                node.style_spans = api.text_node_style_spans(&node);
                if let Some(window) = node.target_surface {
                    let (x, y) = api.surface_world_position(window);
                    node.x += x;
                    node.y += y;
                    node.color[3] *= api.surface_display_opacity(window);
                }
                text.push(TextStamp {
                    clip: node
                        .target_surface
                        .and_then(|id| api.surface_chain_clip(id)),
                    shadow: api.text_node_shadow(&node),
                    layout: api.formatted_text_layout(&node),
                    transform: api.named_font_transform(node.target_surface),
                    node,
                });
            }
        }
        Self {
            canvas: (api.screen_width, api.screen_height),
            images,
            backml,
            perspective,
            mode1,
            fixed16_filters,
            mode3,
            plain_aux,
            fixed16_dual,
            current_prefix_effects,
            text,
            masks,
        }
    }
}

pub(super) struct FramePlan {
    scene: Option<SceneStamp>,
    pub(super) refresh_scene: bool,
    pub(super) present: bool,
    pub(super) movie_active: bool,
    movie: Option<MovieStamp>,
}

#[derive(Default)]
pub(super) struct FrameSchedule {
    scene: Option<SceneStamp>,
    movie: Option<MovieStamp>,
    initialized: bool,
}

/// The sign of sub_46BD50 distinguishes idle, draw and raster-waited draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DrawResult {
    #[default]
    Idle,
    Presented,
    #[cfg(any(gpu_host, test))]
    Waited,
}

#[cfg(any(gpu_host, test))]
impl DrawResult {
    pub(super) fn account_for_present_wait(&mut self, wait: Duration) {
        if *self == Self::Presented && wait >= timing::SHORT_WAIT {
            *self = Self::Waited;
        }
    }
}

impl FrameSchedule {
    pub(super) fn showing_movie(&self) -> bool {
        self.movie.is_some()
    }

    pub(super) fn plan(&self, api: &mut RuntimeTraceApi) -> FramePlan {
        let movie = api.active_global_movie_handle().and_then(|handle| {
            (api.graph_effects.state(handle) == 0).then(|| {
                let key = format!("runtime:movie:{handle}");
                MovieStamp {
                    handle,
                    revision: api
                        .graph_images
                        .contains_key(&key)
                        .then(|| api.graph_image_revision(&key)),
                    size: if api.version_graph.mf_handle == Some(handle) {
                        (0, 0)
                    } else {
                        api.global_movie_size
                    },
                    canvas: (api.screen_width, api.screen_height),
                }
            })
        });
        // Do not consume the scene deadline while its presenter is suspended.
        let mut scene = None;
        if movie.is_none() && (self.scene.is_none() || api.scene_deadline_due()) {
            let current = SceneStamp::capture(api);
            if self.scene.as_ref() != Some(&current) {
                api.graph_redraw_requested.get_or_insert(false);
            }
            if api.take_present_due() || self.scene.is_none() {
                scene = Some(current);
            }
        }
        let refresh_scene = scene.is_some();
        // 91:00 can submit the retained back buffer without traversing
        // the scene or moving the next Graph90:02 refresh deadline.
        let forced = movie.is_none() && api.graph_force_present != 0;
        api.draw_result = if refresh_scene || forced {
            DrawResult::Presented
        } else {
            DrawResult::Idle
        };
        FramePlan {
            scene,
            refresh_scene,
            present: refresh_scene || forced || !self.initialized || movie != self.movie,
            movie_active: movie.is_some(),
            movie,
        }
    }

    pub(super) fn commit(&mut self, plan: FramePlan) {
        if plan.scene.is_some() {
            self.scene = plan.scene;
        }
        self.movie = plan.movie;
        self.initialized = true;
    }
}

/// CPU equivalent of the GPU presenter's retained scene and independent video
/// plane. Only a new sample/state or a due scene frame triggers composition.
#[derive(Default)]
pub(super) struct CpuPresenter {
    schedule: FrameSchedule,
    scene: Option<snapshot::RuntimeFrameComposition>,
    video: Option<snapshot::RuntimeFrameComposition>,
}

impl CpuPresenter {
    pub(super) fn frame(
        &mut self,
        api: &mut RuntimeTraceApi,
    ) -> &snapshot::RuntimeFrameComposition {
        self.frame_with_change(api).0
    }

    pub(super) fn frame_with_change(
        &mut self,
        api: &mut RuntimeTraceApi,
    ) -> (&snapshot::RuntimeFrameComposition, bool) {
        let plan = self.schedule.plan(api);
        let changed = plan.present;
        if plan.present {
            api.performance_profile.begin();
        }
        if plan.refresh_scene {
            self.scene = Some(snapshot::compose_runtime_frame_with_diagnostics(api, true));
        }
        if plan.present {
            self.video = plan.movie_active.then(|| {
                let framebuffer = snapshot::compose_global_movie_frame(api);
                snapshot::RuntimeFrameComposition::new(
                    framebuffer,
                    usize::from(api.directshow_movie_draw_item().is_some()),
                )
            });
            self.schedule.commit(plan);
            api.performance_profile.end(true);
        }
        (self.output().expect("initial presentation"), changed)
    }

    pub(super) fn output(&self) -> Option<&snapshot::RuntimeFrameComposition> {
        self.video.as_ref().or(self.scene.as_ref())
    }
}
