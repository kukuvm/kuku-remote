interface NodeTestApi {
  describe(name: string, fn: () => void | Promise<void>): Promise<void>;
  it(name: string, fn: () => void | Promise<void>): Promise<void>;
}

interface NodeAssertStrict {
  equal<T>(actual: T, expected: T, message?: string): void;
  deepEqual<T>(actual: T, expected: T, message?: string): void;
  ok(value: unknown, message?: string): asserts value;
}

const NODE_TEST_SPEC: string = "node:test";
const NODE_ASSERT_SPEC: string = "node:assert/strict";

const { describe, it }: NodeTestApi = (await import(NODE_TEST_SPEC)) as NodeTestApi;
const assert: NodeAssertStrict = (
  (await import(NODE_ASSERT_SPEC)) as { default: NodeAssertStrict }
).default;

import {
  buildDisplayResolutionPolicyKey,
  clearSavedDisplayResolutionPolicy,
  commitDisplayResolutionPolicyChoice,
  didHostAckPermanentResolution,
  DISPLAY_RES_POLICIES_STORAGE_KEY,
  getSavedDisplayResolutionPolicy,
  shouldAutoApplyPolicyOnConnect,
} from "./displayResolutionPolicy.ts";

function installMockWindow(): Map<string, string> {
  const store = new Map<string, string>();
  Object.defineProperty(globalThis, "window", {
    configurable: true,
    writable: true,
    value: {
      localStorage: {
        getItem: (k: string) => store.get(k) ?? null,
        setItem: (k: string, v: string) => {
          store.set(k, String(v));
        },
        removeItem: (k: string) => {
          store.delete(k);
        },
      },
      addEventListener: () => {},
      removeEventListener: () => {},
      dispatchEvent: () => true,
    },
  });
  Object.defineProperty(globalThis, "CustomEvent", {
    configurable: true,
    writable: true,
    value: class MockCustomEvent {
      type: string;
      constructor(type: string) {
        this.type = type;
      }
    },
  });
  return store;
}

void describe("displayResolutionPolicy", () => {
  void it("builds stable host+target keys with display-0 fallback", () => {
    assert.equal(buildDisplayResolutionPolicyKey("host-abc", "display-1"), "host-abc::display-1");
    assert.equal(buildDisplayResolutionPolicyKey("host-abc", ""), "host-abc::display-0");
    assert.equal(buildDisplayResolutionPolicyKey("", "display-0"), "");
  });

  void it("temporary scope does not write or overwrite future connection rules", () => {
    installMockWindow();
    commitDisplayResolutionPolicyChoice({
      hostId: "host-1",
      targetId: "display-0",
      scope: "temporary",
      spec: { kind: "fixed", width: 1920, height: 1080, hiDpi: false },
    });
    assert.equal(getSavedDisplayResolutionPolicy("host-1", "display-0"), null);
    assert.equal(window.localStorage.getItem(DISPLAY_RES_POLICIES_STORAGE_KEY), null);

    // Existing on_connect rule remains untouched when making a one-off temporary session adjustment
    commitDisplayResolutionPolicyChoice({
      hostId: "host-1",
      targetId: "display-0",
      scope: "on_connect",
      spec: { kind: "fixed", width: 2560, height: 1440, hiDpi: true },
    });
    commitDisplayResolutionPolicyChoice({
      hostId: "host-1",
      targetId: "display-0",
      scope: "temporary",
      spec: { kind: "fixed", width: 1280, height: 720, hiDpi: false },
    });
    const saved = getSavedDisplayResolutionPolicy("host-1", "display-0");
    assert.equal(saved?.scope, "on_connect");
    assert.equal(saved?.width, 2560);
    assert.equal(saved?.height, 1440);
    assert.equal(shouldAutoApplyPolicyOnConnect(saved), true);
  });

  void it("on_connect scope persists fixed, fit_window, and match_mobile rules and clears on restore", () => {
    installMockWindow();
    const fixed = commitDisplayResolutionPolicyChoice({
      hostId: "host-2",
      targetId: "display-0",
      scope: "on_connect",
      spec: { kind: "fixed", width: 1920, height: 1080, hiDpi: true },
    });
    assert.equal(fixed?.scope, "on_connect");
    assert.equal(shouldAutoApplyPolicyOnConnect(fixed), true);

    const fit = commitDisplayResolutionPolicyChoice({
      hostId: "host-2",
      targetId: "display-0",
      scope: "on_connect",
      spec: { kind: "fit_window", width: 0, height: 0, hiDpi: null },
    });
    assert.equal(fit?.kind, "fit_window");
    assert.equal(shouldAutoApplyPolicyOnConnect(fit), true);

    const cleared = commitDisplayResolutionPolicyChoice({
      hostId: "host-2",
      targetId: "display-0",
      scope: "on_connect",
      spec: { kind: "restore", width: 0, height: 0, hiDpi: null },
    });
    assert.equal(cleared, null);
    assert.equal(getSavedDisplayResolutionPolicy("host-2", "display-0"), null);
  });

  void it("permanent scope replaces on_connect rules and handles upgraded vs legacy hosts", () => {
    installMockWindow();
    commitDisplayResolutionPolicyChoice({
      hostId: "host-3",
      targetId: "display-0",
      scope: "on_connect",
      spec: { kind: "fit_window", width: 0, height: 0, hiDpi: null },
    });

    const upgraded = commitDisplayResolutionPolicyChoice({
      hostId: "host-3",
      targetId: "display-0",
      scope: "permanent",
      spec: { kind: "fixed", width: 1920, height: 1080, hiDpi: false },
      hostAckPermanent: didHostAckPermanentResolution("1920x1080 [permanent]"),
    });
    assert.equal(upgraded?.scope, "permanent");
    assert.equal(upgraded?.legacyHostFallback, false);
    assert.equal(shouldAutoApplyPolicyOnConnect(upgraded), false);

    const legacy = commitDisplayResolutionPolicyChoice({
      hostId: "host-3",
      targetId: "display-1",
      scope: "permanent",
      spec: { kind: "fixed", width: 2560, height: 1440, hiDpi: null },
      hostAckPermanent: didHostAckPermanentResolution("2560x1440", [3840, 2160], [2560, 1440]),
    });
    assert.equal(legacy?.legacyHostFallback, true);
    assert.equal(shouldAutoApplyPolicyOnConnect(legacy), true);

    clearSavedDisplayResolutionPolicy("host-3", "display-1");
    assert.equal(getSavedDisplayResolutionPolicy("host-3", "display-1"), null);
  });
});
