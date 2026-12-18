//! The network view: rows, Connect, Disconnect, Copy IP and Copy MAC.

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    let network_view = &ctx.views.network_view;
    {
        let window = ctx.window.clone();
        network_view.list.connect_row_activated(move |list, row| {
            activate_network_row(&window, list, row);
        });
    }

    {
        let window = ctx.window.clone();
        let network_list = network_view.list.clone();
        network_view.connect_wifi.clone().connect_clicked(move |_| {
            run_selected_network_command(&window, &network_list, NetworkCommandValue::ConnectWifi);
        });
    }

    {
        let window = ctx.window.clone();
        let network_list = network_view.list.clone();
        network_view.disconnect.clone().connect_clicked(move |_| {
            run_selected_network_command(
                &window,
                &network_list,
                NetworkCommandValue::DisconnectInterface,
            );
        });
    }

    {
        let network_list = network_view.list.clone();
        network_view.copy_ip.clone().connect_clicked(move |_| {
            copy_selected_network_value(&network_list, NetworkCopyValue::Ip);
        });
    }

    {
        let network_list = network_view.list.clone();
        network_view.copy_mac.clone().connect_clicked(move |_| {
            copy_selected_network_value(&network_list, NetworkCopyValue::Mac);
        });
    }
}
