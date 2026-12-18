//! The audio view's mute buttons (R4.3: they go through the shared toggle).

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    let audio_view = &ctx.views.audio_view;
    {
        let audio_view = audio_view.clone();
        audio_view.mute_output.clone().connect_clicked(move |_| {
            crate::ui::toggle_default_mute(&audio_view, "@DEFAULT_AUDIO_SINK@");
        });
    }

    {
        let audio_view = audio_view.clone();
        audio_view.mute_input.clone().connect_clicked(move |_| {
            crate::ui::toggle_default_mute(&audio_view, "@DEFAULT_AUDIO_SOURCE@");
        });
    }
}
