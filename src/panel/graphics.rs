pub(super) mod apps;
use super::{
    Panel,
    controls::card_rows,
    numeric::{SliderSlot, validate_group_sliders},
};
use crate::profile_store;
use anyhow::{Context as _, Result, ensure};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    Context, Div, InteractiveElement as _, ParentElement as _, PathPromptOptions,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use serde_json::{Value, json};
impl Panel {
    pub(super) fn graphics_target(&self) -> Option<(String, String)> {
        Some((
            self.devices.get(self.selected)?.profile_key.clone(),
            self.game_name(),
        ))
    }

    pub(super) fn graphics_record(&self) -> Result<Value> {
        let (device, app) = self.graphics_target().context("未选择显卡")?;
        let mut row = self.graphics_profile.clone();
        row["DeviceId"] = json!(device);
        row["Application"] = json!(app);
        for s in &self.graphics {
            row[s.choice.profile_key] = json!(s.draft);
        }
        if self
            .frames
            .iter()
            .any(|c| c.field == crate::adl::graphics::frames::Field::Sharpen)
        {
            row["RisVersion.Version"] = json!(if self
                .frames
                .iter()
                .any(|c| c.field == crate::adl::graphics::frames::Field::Desktop)
            {
                2
            } else {
                1
            });
        }
        for c in &self.frames {
            row[c.field.name()] = json!(c.draft);
            if c.field == crate::adl::graphics::frames::Field::BoostPerformance {
                if let Some(map) = row.as_object_mut() {
                    map.remove("BoostMinResolution.Current");
                }
            }
        }
        if let Some(fsr) = &self.fsr_library {
            row["FsrOvrDLLPath.Current"] = json!(if fsr.draft.trim().is_empty() {
                " "
            } else {
                &fsr.draft
            });
        }
        Ok(row)
    }

    pub(super) fn stage_graphics(&mut self, row: &Value) -> Result<()> {
        let (indices, frames) =
            crate::adl::graphics::profile_drafts(&self.graphics, &self.frames, row)?;
        let path = &row["FsrOvrDLLPath.Current"];
        ensure!(path.is_null() || path.is_string(), "FSR 库路径无效");
        let fields = row.as_object().context("图形配置格式无效")?;
        self.graphics_profile
            .as_object_mut()
            .context("图形配置格式无效")?
            .extend(fields.clone());
        for (setting, index) in self.graphics.iter_mut().zip(indices) {
            setting.draft = index;
        }
        if let (Some(path), Some(fsr)) = (path.as_str(), &mut self.fsr_library) {
            fsr.select(path.trim().to_string());
        }
        self.frames = frames;
        self.graphics_dirty = true;
        Ok(())
    }

    fn read_graphics_profile(&mut self) -> Result<()> {
        self.graphics_profile = json!({});
        self.graphics_dirty = false;
        self.confirm_graphics_reset = false;
        let Some((key, app)) = self.graphics_target() else {
            return Ok(());
        };
        if key.is_empty()
            || (self.graphics.is_empty() && self.fsr_library.is_none() && self.frames.is_empty())
        {
            return Ok(());
        }
        let path = self.settings.profiles_path("GraphicsProfiles.json")?;
        let rows = profile_store::load(&path)?;
        if let Some(row) = rows
            .iter()
            .find(|row| profile_store::matches(row, &key, &app))
        {
            self.stage_graphics(row)?;
            self.graphics_dirty = false;
        } else {
            profile_store::save(&path, &key, &app, &self.graphics_record()?)?;
        }
        Ok(())
    }

    fn reset_graphics(&mut self) -> Result<()> {
        if self.games.selected.is_some() {
            self.confirm_graphics_reset = false;
            crate::adl::graphics::apps::settings::defaults(&mut self.graphics, &mut self.frames);
            if let Some(f) = &mut self.fsr_library {
                f.select(String::new());
            }
            return self.save_game(true);
        }
        use crate::adl::graphics::frames::Field::{DeepColor, Desktop};
        self.confirm_graphics_reset = false;
        let driver = self.driver.as_ref().context("AMD 驱动不可用")?;
        let d = self.devices.get(self.selected).context("未选择显卡")?;
        self.graphics = driver.graphics(d, self.skip_graphics_check);
        self.frames = driver.frame_controls(d, self.skip_graphics_check);
        self.fsr_library = driver.fsr_library(d, self.skip_graphics_check);
        let ris2 = self.frames.iter().any(|c| c.field == Desktop);
        let deep = if self.frames.iter().any(|c| c.field == DeepColor) {
            driver.deep_color(d).context("无法读取驱动的默认色深")?.0
        } else {
            0
        };
        for c in &mut self.frames {
            c.draft = c.field.default_value(ris2, deep).clamp(c.min, c.max);
        }
        for s in &mut self.graphics {
            s.draft = match s.choice.profile_key {
                "VerticalSync.Current" | "TextureFilteringQuality.Current" => 1,
                "TessellationLevel.Current" => 7,
                _ => 0,
            };
        }
        if let Some(fsr) = &mut self.fsr_library {
            fsr.select(String::new());
        }
        self.graphics_profile = json!({});
        self.save_graphics(true)
    }

    fn save_graphics(&mut self, reset: bool) -> Result<()> {
        crate::adl::graphics::frames::validate(&self.frames)?;
        if self.games.selected.is_some() {
            return self.save_game(reset);
        }
        let _write = crate::driver_write::lock()?;
        let (key, app) = self.graphics_target().context("未选择显卡")?;
        let row = self.graphics_record()?;
        let path = self.settings.profiles_path("GraphicsProfiles.json")?;
        let mut rows = profile_store::load(&path)?;
        let staged = if key.is_empty() {
            None
        } else {
            profile_store::upsert(&mut rows, &key, &app, &row, reset)?;
            Some(profile_store::staged_json(&path, &json!(&rows))?)
        };
        let driver = self.driver.as_ref().context("AMD 驱动不可用")?;
        let device = &self.devices[self.selected];
        let result = driver
            .apply_graphics(device, &self.graphics)
            .and_then(|()| driver.apply_frames(device, &self.frames))
            .and_then(|()| match &self.fsr_library {
                Some(f) => driver.apply_fsr_override(device, f),
                None => Ok(()),
            });
        self.graphics = driver.graphics(device, self.skip_graphics_check);
        self.frames = driver.frame_controls(device, self.skip_graphics_check);
        self.fsr_library = driver.fsr_library(device, self.skip_graphics_check);
        if result.is_ok() {
            if let Some(staged) = staged {
                staged
                    .persist(&path)
                    .context("已应用图形设置，但保存配置失败")?;
            }
        }
        self.read_graphics_profile()?;
        result
    }

    pub(super) fn change_frame(&mut self, index: usize, val: i32) {
        use crate::adl::graphics::frames::Field::{High, Low};
        let Some(field) = self.frames.get(index).map(|c| c.field) else {
            return;
        };
        if matches!(field, Low | High) {
            if self.chill_linked {
                let target = if field == High {
                    let high = &mut self.frames[index];
                    high.draft = val.clamp(high.min, high.max);
                    high.draft
                } else {
                    self.frames
                        .iter()
                        .find(|c| c.field == High)
                        .map_or(val, |c| c.draft)
                };
                if let Some(low) = self.frames.iter_mut().find(|c| c.field == Low) {
                    low.draft = target.clamp(low.min, low.max);
                }
            } else {
                let indices: Vec<usize> = [Low, High]
                    .into_iter()
                    .filter_map(|target| self.frames.iter().position(|c| c.field == target))
                    .collect();
                if let Some(pos) = indices
                    .iter()
                    .position(|&idx| self.frames[idx].field == field)
                {
                    let mut slots: Vec<SliderSlot> = indices
                        .iter()
                        .map(|&idx| {
                            let c = &self.frames[idx];
                            SliderSlot {
                                value: c.draft,
                                min: c.min,
                                max: c.max,
                            }
                        })
                        .collect();
                    validate_group_sliders(&mut slots, pos, val, 0);
                    for (idx, slot) in indices.into_iter().zip(slots) {
                        self.frames[idx].draft = slot.value;
                    }
                }
            }
        } else {
            let control = &mut self.frames[index];
            control.draft = val.clamp(control.min, control.max);
        }
        self.graphics_dirty = true;
    }
    pub(super) fn render_graphics(
        &self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) -> Div {
        use super::motion::{expand_progress, reveal_row};
        use crate::adl::graphics::frames::Field;
        const GROUPS: &[&[&str]] = &[
            &[
                "DeLagEnabled.Current",
                "ChillEnabled.Current",
                "ChillMinFps.Current",
                "ChillMaxFps.Current",
                "FrtcEnabled.Current",
                "FrtcFrameRateTarget.Current",
            ],
            &[
                "FsrOverride.Current",
                "MlfiOverride.Current",
                "MfgOverride.Current",
                "MfgRatio.Current",
                "MldOverride.Current",
                "NrcOverride.Current",
                "FsrOvrDLLPath.Current",
                "FsrShowInformation.Current",
                "FsrDisableMLSwapchain.Current",
            ],
            &["FrameGenEnabled.Current", "FrameGenAlgorithm.Current"],
            &[
                "BoostMode.Current",
                "BoostPerformance.Current",
                "RisEnabled.Current",
                "RisSharpeningDegree.Current",
                "RisDesktopEnabled.Current",
            ],
            &[
                "VerticalSync.Current",
                "EnhancedSync.Current",
                "OpenGLTripleBuffering.Current",
            ],
            &[
                "AntiAliasingOverride.Current",
                "AntiAliasingMethod.Current",
                "AntiAliasingLevel.Current",
                "AntiAliasingEnhancedQuality.Current",
                "AntiAliasingMorphological.Current",
            ],
            &[
                "AnisotropicOverride.Current",
                "TextureFilteringQuality.Current",
                "SurfaceFormatOptimization.Current",
                "OpenGL10BitPixelFormat.Current",
                "TessellationMode.Current",
                "TessellationLevel.Current",
            ],
        ];
        let mut categories = Vec::new();
        for &keys in GROUPS {
            let mut rows = Vec::new();
            for &key in keys {
                if key == "FsrOvrDLLPath.Current" {
                    if let Some(fsr) = self.fsr_controls(cx) {
                        rows.push(fsr);
                    }
                    continue;
                }
                if let Some((i, control)) = self
                    .frames
                    .iter()
                    .enumerate()
                    .find(|(_, c)| c.field.name() == key)
                {
                    if control.field.experimental() && !self.experimental {
                        continue;
                    }
                    let enabled = control.field.enabled(&self.frames);
                    let reveal = expand_progress(
                        (
                            "graphics-frame-reveal",
                            gpui_kit::SharedString::from(i.to_string()),
                        ),
                        enabled,
                        window,
                        cx,
                    );
                    if !enabled && reveal <= 0.001 {
                        continue;
                    }
                    let label = control.field.label();
                    let row = if control.min == 0 && control.max == 1 {
                        self.toggle_row(
                            ("frame-toggle", i),
                            self.hint_label(label),
                            control.draft != 0,
                            true,
                            move |p, _| p.change_frame(i, i32::from(p.frames[i].draft == 0)),
                            cx,
                        )
                    } else {
                        let mut control_view = if !control.field.entries().is_empty() {
                            self.select(
                                ("frame-choice", i),
                                control
                                    .field
                                    .entries()
                                    .iter()
                                    .map(|s| s.to_string())
                                    .collect(),
                                Some(control.draft as usize),
                                label,
                                crate::panel::controls::SELECT_MAX_WIDTH,
                                move |p, value, _| p.change_frame(i, value as i32),
                                cx,
                            )
                        } else if self.chill_linked && control.field == Field::Low {
                            div().child(format!("{} FPS", control.draft)).opacity(0.5)
                        } else {
                            self.number(
                                super::numeric::Field::Frame(i),
                                control.draft,
                                control.min,
                                control.max,
                                control.step,
                                control.field.unit(),
                                cx,
                            )
                        };
                        if control.field == Field::High {
                            control_view = h_flex()
                                .gap_2()
                                .child(
                                    self.contour_button(
                                        "chill-link",
                                        if self.chill_linked {
                                            "取消联动"
                                        } else {
                                            "联动"
                                        },
                                        true,
                                        None,
                                        |p, _, _| {
                                            p.chill_linked = !p.chill_linked;
                                            if p.chill_linked
                                                && let Some(high_idx) = p
                                                    .frames
                                                    .iter()
                                                    .position(|c| c.field == Field::High)
                                            {
                                                let high_val = p.frames[high_idx].draft;
                                                p.change_frame(high_idx, high_val);
                                            }
                                        },
                                        cx,
                                    )
                                    .min_w(px(44.)),
                                )
                                .child(control_view);
                        }
                        self.setting_row(self.hint_label(label), control_view)
                    };
                    rows.push(reveal_row(row, reveal, 76.));
                }
                if let Some((i, s)) = self
                    .graphics
                    .iter()
                    .enumerate()
                    .find(|(_, s)| s.choice.profile_key == key)
                {
                    if s.choice.experimental && !self.experimental {
                        continue;
                    }
                    let label = s.choice.label;
                    let set = move |p: &mut Panel, index, _: &mut Context<Panel>| {
                        p.graphics[i].draft = index;
                        p.graphics_dirty = true;
                    };
                    if matches!(
                        key,
                        "FsrOverride.Current"
                            | "MlfiOverride.Current"
                            | "MfgOverride.Current"
                            | "MldOverride.Current"
                            | "NrcOverride.Current"
                            | "EnhancedSync.Current"
                            | "OpenGLTripleBuffering.Current"
                            | "AntiAliasingOverride.Current"
                            | "AntiAliasingEnhancedQuality.Current"
                            | "AntiAliasingMorphological.Current"
                            | "SurfaceFormatOptimization.Current"
                    ) {
                        rows.push(self.toggle_row(
                            ("graphics-toggle", i),
                            self.hint_label(label),
                            s.draft != 0,
                            true,
                            move |p, cx| set(p, usize::from(p.graphics[i].draft == 0), cx),
                            cx,
                        ));
                    } else {
                        rows.push(
                            self.setting_row(
                                self.hint_label(label),
                                self.select(
                                    ("graphics-choice", i),
                                    s.choice
                                        .entries
                                        .iter()
                                        .map(|(label, _)| label.to_string())
                                        .collect(),
                                    Some(s.draft),
                                    label,
                                    crate::panel::controls::SELECT_MAX_WIDTH,
                                    set,
                                    cx,
                                ),
                            ),
                        );
                    }
                }
            }
            if !rows.is_empty() {
                categories.push(card_rows(rows, cx));
            }
        }
        let page = div()
            .flex()
            .flex_col()
            .gap_2()
            .when(!self.fsr_activity.is_empty(), |page| {
                page.child(
                    div()
                        .flex()
                        .flex_col()
                        .children(self.fsr_activity.iter().cloned()),
                )
            });
        if self.graphics.is_empty() && self.fsr_library.is_none() && self.frames.is_empty() {
            return page.child("当前显卡没有可读取的图形设置");
        }
        page.when(!categories.is_empty(), |page| {
            page.child(self.setting_sections(categories, cx))
        })
    }

    fn fsr_controls(&self, cx: &mut Context<Self>) -> Option<Div> {
        let fsr = self.fsr_library.as_ref()?;
        let mut section = v_flex();
        let mut row = h_flex().gap_2();
        row = row.child(self.contour_button(
            "fsr-pick",
            "选择 DLL…",
            true,
            None,
            |p, _, cx| {
                let device = p.devices[p.selected].index;
                let game = p.games.selected.clone();
                let picker = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("选择 AMD FSR 库".into()),
                });
                cx.spawn(async move |view, cx| {
                    let selected = async { Ok::<_, anyhow::Error>(picker.await??) }.await;
                    let _ = view.update(cx, |p, cx| {
                        if p.games.selected != game
                            || p.devices.get(p.selected).is_none_or(|d| d.index != device)
                        {
                            return;
                        }
                        match selected {
                            Ok(Some(paths)) => {
                                if let (Some(path), Some(fsr)) = (paths.first(), &mut p.fsr_library)
                                {
                                    if path.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
                                        let name = s.to_ascii_lowercase();
                                        name.starts_with("amdxcff") && name.ends_with(".dll")
                                    }) {
                                        fsr.select(path.to_string_lossy().into_owned());
                                        p.graphics_dirty = true;
                                    } else {
                                        p.graphics_status =
                                            "请选择 amdxcff 开头的 AMD FSR DLL 文件".into();
                                    }
                                }
                            }
                            Err(err) => p.graphics_status = err.to_string(),
                            Ok(None) => {}
                        }
                        cx.notify();
                    });
                })
                .detach();
            },
            cx,
        ));
        row = row.child(self.contour_button(
            "fsr-default",
            "驱动默认库",
            true,
            None,
            |p, _, _| {
                if let Some(fsr) = &mut p.fsr_library {
                    fsr.select(String::new());
                    p.graphics_dirty = true;
                }
            },
            cx,
        ));
        section = section.child(
            self.setting_row(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(
                        self.hint_label("FSR 覆盖库")
                            .whitespace_nowrap()
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .id("fsr-library-description")
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .tooltip(self.tooltip_owned(fsr.description.clone().into()))
                            .child(fsr.description.clone()),
                    ),
                row,
            ),
        );
        if self.experimental {
            let path = fsr.path().display().to_string();
            section = section.child(
                div()
                    .id("fsr-library-path")
                    .w_full()
                    .px_4()
                    .pb_2p5()
                    .text_xs()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_color(cx.theme().muted_foreground)
                    .tooltip(self.tooltip_owned(path.clone().into()))
                    .child(path),
            );
        }
        Some(section)
    }

    pub(super) fn graphics_actions(&self, cx: &mut Context<Self>) -> Div {
        let mut actions = h_flex().flex_wrap().gap_2();
        if self.graphics.is_empty() && self.fsr_library.is_none() && self.frames.is_empty() {
            return actions;
        }
        let changed = self.graphics_dirty
            || self
                .frames
                .iter()
                .any(|c| c.field.enabled(&self.frames) && c.current != c.draft)
            || self.graphics.iter().any(|s| s.draft != s.current)
            || self
                .fsr_library
                .as_ref()
                .is_some_and(|f| f.current != f.draft);
        actions = actions.child(self.primary_button(
            "graphics-apply",
            "应用",
            changed,
            Some("应用显卡设置。"),
            |p, _, _| {
                p.graphics_status = p
                    .save_graphics(false)
                    .map(|()| "图形设置已应用".into())
                    .unwrap_or_else(|e| e.to_string());
            },
            cx,
        ));
        if !self.graphics.is_empty() || !self.frames.is_empty() || self.fsr_library.is_some() {
            if self.confirm_graphics_reset {
                actions = actions.child(
                    h_flex()
                        .gap_2()
                        .child(if self.games.selected.is_some() {
                            "恢复所选游戏的图形默认设置？"
                        } else {
                            "恢复这张显卡的全局图形默认设置？"
                        })
                        .child(self.danger_button(
                            "confirm-graphics-reset",
                            "确认重置",
                            None,
                            |p, _, _| {
                                p.graphics_status = match p.reset_graphics() {
                                    Ok(()) => "图形设置已重置".into(),
                                    Err(err) => err.to_string(),
                                };
                            },
                            cx,
                        ))
                        .child(self.contour_button(
                            "cancel-graphics-reset",
                            "取消",
                            true,
                            None,
                            |p, _, _| p.confirm_graphics_reset = false,
                            cx,
                        )),
                );
            } else {
                actions = actions.child(self.contour_button(
                    "graphics-reset",
                    "重置",
                    true,
                    Some("将显卡设置恢复为默认值。"),
                    |p, _, _| p.confirm_graphics_reset = true,
                    cx,
                ));
            }
        }
        actions = actions.child(self.transfer_buttons(super::transfer::Kind::Graphics, cx));
        if self.devices.get(self.selected).is_some() {
            actions = actions.child(if self.confirm_cache {
                self.danger_button(
                    "clear-shaders",
                    "确认清除着色器缓存",
                    Some("清除基于磁盘的着色器缓存内容。"),
                    |p, _, _| {
                        p.confirm_cache = false;
                        p.graphics_status = crate::integration::cache::clear_shader_cache()
                            .map(|()| "已清除着色器缓存".to_owned())
                            .unwrap_or_else(|e| e.to_string());
                    },
                    cx,
                )
            } else {
                self.contour_button(
                    "clear-shaders",
                    "清除着色器缓存",
                    true,
                    Some("清除基于磁盘的着色器缓存内容。"),
                    |p, _, _| p.confirm_cache = true,
                    cx,
                )
            });
            if self.confirm_cache {
                actions = actions.child(self.contour_button(
                    "cancel-clear-shaders",
                    "取消",
                    true,
                    None,
                    |p, _, _| p.confirm_cache = false,
                    cx,
                ));
            }
        }
        actions
    }
    pub(super) fn read_device_details(&mut self) {
        self.read_video();
        self.graphics.clear();
        self.frames.clear();
        self.fsr_library = None;
        self.info.clear();
        self.graphics_status.clear();
        self.refresh_games();
        if let (Some(driver), Some(device)) = (&self.driver, self.devices.get(self.selected)) {
            self.graphics = driver.graphics(device, self.skip_graphics_check);
            self.frames = driver.frame_controls(device, self.skip_graphics_check);
            self.fsr_library = driver.fsr_library(device, self.skip_graphics_check);
            self.info = driver.information(device);
        }
        if let Err(err) = self.read_graphics_profile() {
            self.graphics_status = err.to_string();
        }
    }
}
