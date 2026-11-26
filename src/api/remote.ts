import { invoke } from "@tauri-apps/api/core";
import type {
  AccountSessionView,
  AgentHostStatusView,
  BuildFlavorInfo,
  BuiltinKeymapSummary,
  ConnectedHostView,
  CreatedShortcutArtifact,
  DiscoveredPeer,
  InputDomainEvent,
  KeymapProfile,
  LocalPackagePreview,
  MeshNodeSummary,
  OfficialRelayNodeCert,
  RemoteAppEntry,
  RemoteAppLaunchUri,
  RemoteInstallOutcome,
  RemoteShortcutRequest,
  RemoteTargetSummary,
  SavedHostBookmark,
  SelfHostedRelayNode,
  TouchSlotCommand,
} from "../types/remote";

/**
 * Sole IPC boundary for `apps/kuku-remote` (`docs/04-AI-VIBE-CODING-RULES.md` §2.2).
 */
export const remoteApi = {
  getBuildFlavorInfo(): Promise<BuildFlavorInfo> {
    return invoke<BuildFlavorInfo>("get_build_flavor_info");
  },

  getAccountSession(): Promise<AccountSessionView> {
    return invoke<AccountSessionView>("get_account_session");
  },

  signInPioneerAccount(email: string, cloudUrl?: string | null): Promise<AccountSessionView> {
    return invoke<AccountSessionView>("sign_in_pioneer_account", {
      email,
      cloudUrl: cloudUrl && cloudUrl.trim() ? cloudUrl.trim() : null,
    });
  },

  signOutAccount(): Promise<AccountSessionView> {
    return invoke<AccountSessionView>("sign_out_account");
  },

  listCloudMeshNodes(): Promise<MeshNodeSummary[]> {
    return invoke<MeshNodeSummary[]>("list_cloud_mesh_nodes");
  },

  refreshCloudPolicy(): Promise<AccountSessionView> {
    return invoke<AccountSessionView>("refresh_cloud_policy");
  },

  connectCloudRelayNode(
    targetDeviceId: string,
    securityPin?: string | null,
    preferredOfficialNodeId?: string | null
  ): Promise<ConnectedHostView> {
    return invoke<ConnectedHostView>("connect_cloud_relay_node", {
      targetDeviceId,
      securityPin: securityPin && securityPin.trim() ? securityPin.trim() : null,
      preferredOfficialNodeId:
        preferredOfficialNodeId && preferredOfficialNodeId.trim()
          ? preferredOfficialNodeId.trim()
          : null,
    });
  },

  listOfficialRelayNodes(): Promise<OfficialRelayNodeCert[]> {
    return invoke<OfficialRelayNodeCert[]>("list_official_relay_nodes");
  },

  listSelfHostedRelays(): Promise<SelfHostedRelayNode[]> {
    return invoke<SelfHostedRelayNode[]>("list_self_hosted_relays");
  },

  addSelfHostedRelay(
    name: string,
    wsUrl: string,
    accessToken?: string | null,
    serverPubkeyHex?: string | null
  ): Promise<SelfHostedRelayNode[]> {
    return invoke<SelfHostedRelayNode[]>("add_self_hosted_relay", {
      name,
      wsUrl,
      accessToken: accessToken && accessToken.trim() ? accessToken.trim() : null,
      serverPubkeyHex:
        serverPubkeyHex && serverPubkeyHex.trim() ? serverPubkeyHex.trim() : null,
    });
  },

  removeSelfHostedRelay(id: string): Promise<SelfHostedRelayNode[]> {
    return invoke<SelfHostedRelayNode[]>("remove_self_hosted_relay", { id });
  },

  connectSelfHostedRoom(
    wsUrl: string,
    roomId: string,
    accessToken?: string | null,
    securityPin?: string | null
  ): Promise<ConnectedHostView> {
    return invoke<ConnectedHostView>("connect_self_hosted_room_node", {
      wsUrl,
      roomId,
      accessToken: accessToken && accessToken.trim() ? accessToken.trim() : null,
      securityPin: securityPin && securityPin.trim() ? securityPin.trim() : null,
    });
  },

  smartConnectMeshNode(
    node: MeshNodeSummary,
    securityPin?: string | null,
    selfHostedRelayId?: string | null,
    preferredOfficialNodeId?: string | null
  ): Promise<ConnectedHostView> {
    return invoke<ConnectedHostView>("smart_connect_mesh_node", {
      node,
      securityPin: securityPin && securityPin.trim() ? securityPin.trim() : null,
      selfHostedRelayId:
        selfHostedRelayId && selfHostedRelayId.trim() ? selfHostedRelayId.trim() : null,
      preferredOfficialNodeId:
        preferredOfficialNodeId && preferredOfficialNodeId.trim()
          ? preferredOfficialNodeId.trim()
          : null,
    });
  },

  listSavedBookmarks(): Promise<SavedHostBookmark[]> {
    return invoke<SavedHostBookmark[]>("list_saved_bookmarks");
  },

  scanLanHosts(timeoutMs = 600): Promise<DiscoveredPeer[]> {
    return invoke<DiscoveredPeer[]>("scan_lan_hosts", { timeoutMs });
  },

  connectRemoteHost(
    addr: string,
    securityPin: string | null,
    remember = true
  ): Promise<ConnectedHostView> {
    return invoke<ConnectedHostView>("connect_remote_host", {
      addr,
      securityPin: securityPin && securityPin.trim() ? securityPin.trim() : null,
      remember,
    });
  },

  disconnectRemoteHost(hostId: string): Promise<void> {
    return invoke<void>("disconnect_remote_host", { hostId });
  },

  listConnectedHosts(): Promise<ConnectedHostView[]> {
    return invoke<ConnectedHostView[]>("list_connected_hosts");
  },

  refreshHostTargets(hostId: string): Promise<RemoteTargetSummary[]> {
    return invoke<RemoteTargetSummary[]>("refresh_host_targets", { hostId });
  },

  controlRemoteTarget(
    hostId: string,
    targetId: string,
    action: "start" | "stop" | "clone" | "blackout_on" | "blackout_off",
    extra?: string | null
  ): Promise<RemoteTargetSummary[]> {
    return invoke<RemoteTargetSummary[]>("control_remote_target", {
      hostId,
      targetId,
      action,
      extra: extra ?? null,
    });
  },

  subscribeRemoteStream(hostId: string, targetId: string, maxFps = 90): Promise<void> {
    return invoke<void>("subscribe_remote_stream", { hostId, targetId, maxFps });
  },

  pollRemoteFrame(hostId: string, lastSeq: number): Promise<ArrayBuffer> {
    return invoke<ArrayBuffer>("poll_remote_frame", { hostId, lastSeq });
  },

  sendRemoteMultitouch(
    hostId: string,
    slots: TouchSlotCommand[],
    normalized = false
  ): Promise<void> {
    return invoke<void>("send_remote_multitouch", { hostId, slots, normalized });
  },

  sendRemoteNav(
    hostId: string,
    nav: "back" | "home" | "recents" | "vol_up" | "vol_down" | "rotate" | "wake" | "lock"
  ): Promise<void> {
    return invoke<void>("send_remote_nav", { hostId, nav });
  },

  sendRemoteHidKey(hostId: string, usbHidUsage: number, pressed: boolean): Promise<void> {
    return invoke<void>("send_remote_hid_key", { hostId, usbHidUsage, pressed });
  },

  sendRemoteText(hostId: string, text: string): Promise<void> {
    return invoke<void>("send_remote_text", { hostId, text });
  },

  getRemoteClipboard(hostId: string, targetId: string): Promise<string> {
    return invoke<string>("get_remote_clipboard", { hostId, targetId });
  },

  setRemoteClipboard(hostId: string, targetId: string, text: string): Promise<void> {
    return invoke<void>("set_remote_clipboard", { hostId, targetId, text });
  },

  listRemoteApps(hostId: string, targetId: string): Promise<RemoteAppEntry[]> {
    return invoke<RemoteAppEntry[]>("list_remote_apps", { hostId, targetId });
  },

  launchRemoteApp(
    hostId: string,
    targetId: string,
    packageName: string,
    autoStart = true,
    orientation?: string | null
  ): Promise<void> {
    return invoke<void>("launch_remote_app", {
      hostId,
      targetId,
      packageName,
      autoStart,
      orientation: orientation ?? null,
    });
  },

  ensureRemoteAppReady(launch: RemoteAppLaunchUri): Promise<ConnectedHostView> {
    return invoke<ConnectedHostView>("ensure_remote_app_ready", { launch });
  },

  inspectLocalPackage(path: string): Promise<LocalPackagePreview> {
    return invoke<LocalPackagePreview>("inspect_local_package", { path });
  },

  installLocalPackageToRemote(
    hostId: string,
    targetId: string,
    packagePath: string,
    autoLaunch = true
  ): Promise<RemoteInstallOutcome> {
    return invoke<RemoteInstallOutcome>("install_local_package_to_remote", {
      hostId,
      targetId,
      packagePath,
      autoLaunch,
    });
  },

  registerDesktopAppShortcut(
    req: RemoteShortcutRequest
  ): Promise<[CreatedShortcutArtifact, string]> {
    return invoke<[CreatedShortcutArtifact, string]>("register_desktop_app_shortcut", { req });
  },

  openStandaloneRemoteWindow(launch: RemoteAppLaunchUri): Promise<void> {
    return invoke<void>("open_standalone_remote_window", { launch });
  },

  listBuiltinKeymapPresets(): Promise<BuiltinKeymapSummary[]> {
    return invoke<BuiltinKeymapSummary[]>("list_builtin_keymap_presets");
  },

  getBuiltinKeymapProfile(presetId: string, packageName: string): Promise<KeymapProfile> {
    return invoke<KeymapProfile>("get_builtin_keymap_profile", { presetId, packageName });
  },

  sendRemoteDomainEvent(
    hostId: string,
    targetId: string,
    event: InputDomainEvent
  ): Promise<void> {
    return invoke<void>("send_remote_domain_event", { hostId, targetId, event });
  },

  takePendingLaunchUri(): Promise<RemoteAppLaunchUri | null> {
    return invoke<RemoteAppLaunchUri | null>("take_pending_launch_uri");
  },

  takePendingPackagePaths(): Promise<string[]> {
    return invoke<string[]>("take_pending_package_paths");
  },

  getAgentHostStatus(): Promise<AgentHostStatusView> {
    return invoke<AgentHostStatusView>("get_agent_host_status");
  },

  stopAllAgentSessions(reason?: string): Promise<AgentHostStatusView> {
    return invoke<AgentHostStatusView>("stop_all_agent_sessions", {
      reason: reason ?? null,
    });
  },

  resumeAgentHosting(): Promise<AgentHostStatusView> {
    return invoke<AgentHostStatusView>("resume_agent_hosting");
  },
};
