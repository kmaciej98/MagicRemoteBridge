// SPDX-License-Identifier: Apache-2.0

//! The rule in the Windows firewall that lets the TV in.

use std::path::Path;

use windows::{
    core::BSTR,
    Win32::{
        Foundation::{VARIANT_TRUE, WIN32_ERROR},
        NetworkManagement::WindowsFirewall::{
            INetFwPolicy2, INetFwRule, INetFwRules, NetFwPolicy2, NetFwRule, NET_FW_ACTION_ALLOW,
            NET_FW_IP_PROTOCOL_TCP, NET_FW_PROFILE2_ALL, NET_FW_RULE_DIR_IN,
        },
        System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    },
};

use super::shortcut::with_com;
use crate::{error::Context, log, Result, NAME};

/// RPC_S_SERVER_UNAVAILABLE and EPT_S_NOT_REGISTERED.
const SERVICE_NOT_REACHABLE: [WIN32_ERROR; 2] = [WIN32_ERROR(1722), WIN32_ERROR(1753)];

/// For this program only and from the local network only. Any port, so that the port can be changed in the settings.
pub fn allow(exe: &Path) -> Result<()> {
    let exe = exe.display().to_string();
    with_com(|| {
        let rules = rules()?;
        remove_all(&rules)?;
        // SAFETY: COM is initialized in this thread and the arguments are valid for the calls.
        unsafe {
            let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)?;
            rule.SetName(&BSTR::from(NAME))?;
            rule.SetDescription(&BSTR::from(
                "Lets TVs in the local network connect to MagicRemoteBridge.",
            ))?;
            rule.SetGrouping(&BSTR::from(NAME))?;
            rule.SetApplicationName(&BSTR::from(&exe))?;
            // The protocol has to be set before the ports.
            rule.SetProtocol(NET_FW_IP_PROTOCOL_TCP.0)?;
            rule.SetLocalPorts(&BSTR::from("*"))?;
            rule.SetRemoteAddresses(&BSTR::from("LocalSubnet"))?;
            rule.SetDirection(NET_FW_RULE_DIR_IN)?;
            rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
            rule.SetAction(NET_FW_ACTION_ALLOW)?;
            rule.SetEnabled(VARIANT_TRUE)?;
            rules.Add(&rule)
        }
    })
    .or_else(ignore_if_switched_off)
    .context("adding the firewall rule")
}

pub fn remove() -> Result<()> {
    with_com(|| remove_all(&rules()?))
        .or_else(ignore_if_switched_off)
        .context("removing the firewall rule")
}

fn rules() -> windows::core::Result<INetFwRules> {
    // SAFETY: COM is initialized in this thread by `with_com`, the only way to get here.
    unsafe {
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        policy.Rules()
    }
}

fn remove_all(rules: &INetFwRules) -> windows::core::Result<()> {
    let name = BSTR::from(NAME);
    // Names need not be unique and each call removes one rule. The limit is only there so that this always ends.
    for _ in 0..100 {
        // SAFETY: The interface and the name are valid.
        if unsafe { rules.Item(&name) }.is_err() {
            break;
        }
        // SAFETY: As above.
        unsafe { rules.Remove(&name) }?;
    }
    Ok(())
}

/// Some people switch off the whole firewall service. Then no rule can be added and none is needed.
fn ignore_if_switched_off(e: windows::core::Error) -> windows::core::Result<()> {
    if SERVICE_NOT_REACHABLE
        .iter()
        .any(|reason| reason.to_hresult() == e.code())
    {
        log::warning!("The Windows firewall does not run, so there is no rule for it");
        return Ok(());
    }
    Err(e)
}
