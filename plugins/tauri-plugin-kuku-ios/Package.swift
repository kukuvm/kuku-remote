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
            name: "KukuIosPlugin",
            path: "Sources"
        ),
    ]
)
