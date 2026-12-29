//! The crate's own `host/wire` vectors and the declarations they load, each the JSON text the driver reads, kept as
//! Rust text because the kit's `purity` check allows a Rust repository no file of another kind.

pub(crate) const A_PROVIDER_WHOSE_PLUGIN_LEAVES_IS_WITHDRAWN: &str = r#"{
  "id": "host/wire/a-provider-whose-plugin-leaves-is-withdrawn",
  "op": "host",
  "covers": "host",
  "given": {
    "exporter": {
      "stubHost": {
        "mode": "serve",
        "libraries": [{ "stubHostDeclaration": "DECLARATION" }],
        "plugins": [{ "name": "alpha", "directory": "alpha", "manifest": "alpha/manifest.json", "scope": true }],
        "exports": [
          {
            "capabilities": ["stub-host.relay"],
            "endpoint": "relay",
            "secret": "the-kit-secret-of-at-least-thirty-two-bytes"
          }
        ]
      },
      "plugins": [{ "name": "alpha", "relay": "provides" }],
      "readyAfter": "tick 1 first",
      "releaseAlone": { "plugin": "alpha", "after": "log beta info \"greeted hello beta from alpha\"" }
    },
    "stubHost": {
      "mode": "serve",
      "libraries": [{ "stubHostDeclaration": "DECLARATION" }],
      "plugins": [{ "name": "beta", "directory": "beta", "manifest": "beta/manifest.json", "scope": true }],
      "imports": [{ "endpoint": "relay", "secret": "the-kit-secret-of-at-least-thirty-two-bytes" }]
    },
    "plugins": [
      {
        "name": "beta",
        "relay": "consumes",
        "activate": [{ "greet": "beta" }, { "awaitWithdrawn": true }]
      }
    ],
    "stopAfter": "tick 1 first"
  },
  "then": {
    "record": {
      "equals": [
        "start",
        "open beta scoped",
        "log beta info \"greeted hello beta from alpha\"",
        "log beta info \"relay withdrawn\"",
        "started 1",
        "outcome beta activated no-detail",
        "tick 1 first",
        "stop"
      ]
    },
    "exit": 0,
    "exporter": {
      "record": {
        "equals": ["start", "open alpha scoped", "started 1", "outcome alpha activated no-detail", "tick 1 first", "stop"]
      },
      "exit": 0
    }
  }
}"#;

pub(crate) const EVERY_KIND_CROSSES_TO_A_RUST_PROVIDER: &str = r#"{
  "id": "host/wire/every-kind-crosses-to-a-rust-provider",
  "op": "host",
  "covers": "host",
  "given": {
    "exporter": {
      "stubHost": {
        "mode": "serve",
        "libraries": [
          { "binary": "DESCRIBED", "declaration": "MIRRORS" },
          { "binary": "PROBE", "declaration": "SUBSCRIPTIONS" }
        ],
        "plugins": [{ "name": "alpha", "directory": "alpha", "manifest": "alpha/manifest.json", "scope": true }],
        "exports": [
          {
            "capabilities": ["described.mirroring", "described.walking", "wire.subscriptions"],
            "endpoint": "mirrors",
            "secret": "the-kit-secret-of-at-least-thirty-two-bytes"
          }
        ]
      },
      "plugins": [{ "name": "alpha", "mirrors": "provides", "subscriptions": "provides" }],
      "readyAfter": "tick 1 first"
    },
    "stubHost": {
      "mode": "serve",
      "libraries": [
        { "binary": "DESCRIBED", "declaration": "MIRRORS" },
        { "binary": "PROBE", "declaration": "SUBSCRIPTIONS" }
      ],
      "plugins": [{ "name": "beta", "directory": "beta", "manifest": "beta/manifest.json", "scope": true }],
      "imports": [{ "endpoint": "mirrors", "secret": "the-kit-secret-of-at-least-thirty-two-bytes" }]
    },
    "plugins": [
      {
        "name": "beta",
        "mirrors": "consumes",
        "subscriptions": "consumes",
        "activate": [
          { "mirror": "scalars" },
          { "mirror": "texts" },
          { "mirror": "reflect" },
          { "mirror": "refuse" },
          { "mirror": "tree" },
          { "mirror": "outline" },
          { "mirror": "walk" },
          { "mirror": "lend" },
          { "mirror": "listen" }
        ]
      }
    ],
    "stopAfter": "tick 1 first"
  },
  "then": {
    "record": {
      "equals": [
        "start",
        "open beta scoped",
        "log beta info \"mirrored scalars 7 1.25 4294967290 2 42\"",
        "log beta info \"found the first letter, missing NONE, measured 253, weighed 3\"",
        "log beta info \"reflected every member\"",
        "log beta info \"reflecting refused: the sample asked to be refused\"",
        "log beta info \"treed {\\\"label\\\":\\\"treed\\\",\\\"tags\\\":[\\\"first\\\",null,\\\"third\\\"],\\\"ratio\\\":0.25,\\\"held\\\":{\\\"on\\\":true,\\\"items\\\":[null,1.5]}}\"",
        "log beta info \"outlined root@0 inner@1 after@1\"",
        "log beta info \"walked from 40 to 45, waited 3\"",
        "log beta info \"lent a counter adding to 1005, refused: the counter refuses 13\"",
        "log beta info \"heard 7 until released\"",
        "started 1",
        "outcome beta activated no-detail",
        "tick 1 first",
        "stop"
      ]
    },
    "exit": 0,
    "exporter": {
      "record": {
        "equals": [
          "start",
          "open alpha scoped",
          "started 1",
          "outcome alpha activated no-detail",
          "tick 1 first",
          "log alpha info \"released subscription 1\"",
          "stop"
        ]
      },
      "exit": 0
    }
  }
}"#;

pub(crate) const LIBRARY_PUBLISHES_THE_MIRROR: &str = r#"{
  "importName": "described-contracts",
  "version": "1.0.0",
  "describedBy": "described_both_published_contracts",
  "contracts": [
    { "capability": "described.mirroring", "revision": 1 },
    { "capability": "described.walking", "revision": 1 }
  ]
}"#;

pub(crate) const A_METHOD_PASSES_ON_AN_UNKNOWN_OUTCOME: &str = r#"{
  "id": "host/wire/a-method-passes-on-an-unknown-outcome",
  "op": "host",
  "covers": "host",
  "given": {
    "exporter": {
      "stubHost": {
        "mode": "serve",
        "libraries": [{ "binary": "DESCRIBED", "declaration": "SERVICES" }],
        "plugins": [{ "name": "alpha", "directory": "alpha", "manifest": "alpha/manifest.json", "scope": true }],
        "exports": [
          {
            "capabilities": ["described.mirroring"],
            "endpoint": "mirrors",
            "secret": "the-kit-secret-of-at-least-thirty-two-bytes"
          }
        ]
      },
      "plugins": [{ "name": "alpha", "mirrors": "provides", "consumes": ["weivel.log", "described-mirror"] }],
      "readyAfter": "tick 1 first"
    },
    "stubHost": {
      "mode": "serve",
      "libraries": [{ "binary": "DESCRIBED", "declaration": "MIRRORS" }],
      "plugins": [{ "name": "beta", "directory": "beta", "manifest": "beta/manifest.json", "scope": true }],
      "imports": [{ "endpoint": "mirrors", "secret": "the-kit-secret-of-at-least-thirty-two-bytes" }]
    },
    "plugins": [{ "name": "beta", "mirrors": "consumes", "activate": [{ "mirror": "lost" }] }],
    "stopAfter": "tick 1 first"
  },
  "then": {
    "record": {
      "equals": [
        "start",
        "open beta scoped",
        "log beta info \"finding ended unknown\"",
        "started 1",
        "outcome beta activated no-detail",
        "tick 1 first",
        "stop"
      ]
    },
    "exit": 0,
    "exporter": {
      "record": {
        "equals": ["start", "open alpha scoped", "started 1", "outcome alpha activated no-detail", "tick 1 first", "stop"]
      },
      "exit": 0
    }
  }
}"#;

pub(crate) const TWO_CAPABILITIES_OF_ONE_EXPORT_ARE_EACH_SERVED: &str = r#"{
  "id": "host/wire/two-capabilities-of-one-export-are-each-served",
  "op": "host",
  "covers": "host",
  "given": {
    "exporter": {
      "stubHost": {
        "mode": "serve",
        "libraries": [{ "stubHostDeclaration": "DECLARATION" }],
        "plugins": [{ "name": "alpha", "directory": "alpha", "manifest": "alpha/manifest.json", "scope": true }],
        "exports": [
          {
            "capabilities": ["stub-host.relay", "stub-host.relay-also"],
            "endpoint": "relay",
            "secret": "the-kit-secret-of-at-least-thirty-two-bytes"
          }
        ]
      },
      "plugins": [{ "name": "alpha", "relay": "provides", "relayAlsoAs": "stub-host.relay-also" }],
      "readyAfter": "tick 1 first"
    },
    "stubHost": {
      "mode": "serve",
      "libraries": [{ "stubHostDeclaration": "DECLARATION" }],
      "plugins": [{ "name": "beta", "directory": "beta", "manifest": "beta/manifest.json", "scope": true }],
      "imports": [{ "endpoint": "relay", "secret": "the-kit-secret-of-at-least-thirty-two-bytes" }]
    },
    "plugins": [
      {
        "name": "beta",
        "relay": "consumes",
        "relayAlsoAs": "stub-host.relay-also",
        "activate": [
          { "greetAs": { "capability": "stub-host.relay-also", "name": "beta" } },
          { "greetAs": { "capability": "stub-host.relay", "name": "beta" } }
        ]
      }
    ],
    "stopAfter": "tick 1 first"
  },
  "then": {
    "record": {
      "equals": [
        "start",
        "open beta scoped",
        "log beta info \"greeted hello beta from alpha as stub-host.relay-also\"",
        "log beta info \"greeted hello beta from alpha\"",
        "started 1",
        "outcome beta activated no-detail",
        "tick 1 first",
        "stop"
      ]
    },
    "exit": 0,
    "exporter": {
      "record": {
        "equals": ["start", "open alpha scoped", "started 1", "outcome alpha activated no-detail", "tick 1 first", "stop"]
      },
      "exit": 0
    }
  }
}"#;
