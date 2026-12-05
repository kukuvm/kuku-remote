// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "KukuIosPlugin",
    platforms: [.iOS(.v17)],
    products: [
        .library(
            name: "KukuIosPlugin",
            targets: ["KukuIosPlugin"]
        ),
    ],
    targets: [
        .target(
            name: "CKukuIosRing",
            path: "CSources",
            publicHeadersPath: "include"
        ),
        .target(
            name: "KukuIosPlugin",
            dependencies: ["CKukuIosRing"],
            path: "Sources"
        ),
    ]
)
