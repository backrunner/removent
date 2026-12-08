# Removent iPhone and iPad submission materials

Candidate **0.2.0 (1)**, bundle ID `com.alkinum.removent.mobile`, minimum iOS / iPadOS 26. The English and Simplified Chinese listing, reviewer walkthrough and native captures were refreshed on 8 December 2026. The [Connect field guide](review-guide.zh-CN.md) covers a first release. The Mac host is distributed separately through GitHub Releases.

## Local handoff

The [private ZIP](../../../dist/app-store-ios/0.2.0-1/Removent-iOS-0.2.0-1-private.zip) is for the release owner. In App Store Connect, enter the individual fields and upload the selected images and review attachment. Keep the reviewer’s contact and provider credentials in the ignored `userdata/release/` directory. The ignored `dist/app-store-ios/` directory holds Apple submission receipts, recordings, signed exports and the assembled ZIP.

| Asset | Location |
| --- | --- |
| Name, subtitle, keywords, promotional text, URLs, category and pricing | [metadata.json](metadata.json) |
| Product descriptions and separate TestFlight text | [English](en-US/description.txt) and [简体中文](zh-Hans/description.txt) |
| Review walkthrough and account fields | [English notes](review-notes.en.txt) and `connect-payload.private.json` in the private ZIP |
| Privacy, export, age rating and third-party notices | [Compliance worksheet](compliance.md), dependency and notice inventories, both updated policy texts, the bundled privacy manifest and acknowledgements |
| Store icon | `AppIcon.png` in the ZIP, copied from the iOS asset catalog |
| Native screenshots | [Screenshots](../../../dist/app-store-ios/0.2.0-1/screenshots), five per locale and display size |
| Review attachment | [iPad session recording](../../../dist/app-store-ios/0.2.0-1/review-demo.mp4) |
| App Store distribution build | [Signed IPA](../../../dist/app-store-ios/0.2.0-1/distribution/app-store/RemoventMobile.ipa) and [signed export verification](../../../dist/app-store-ios/0.2.0-1/distribution/signed-export.json) |
| Validation and open items | [Readiness report](../../../dist/app-store-ios/0.2.0-1/readiness.json), screenshot and package manifests in the ZIP |

Each language includes iPhone 17 (1206 × 2622), iPhone 17 Pro Max (1320 × 2868), and 13-inch iPad Pro (2064 × 2752) captures. The two session images use the corresponding landscape dimensions. Lead with the remote desktop, then show typing, saved computers, connection setup and settings. [Apple screenshot specifications](https://developer.apple.com/help/app-store-connect/reference/app-information/screenshot-specifications/)

## Evidence and verification

`StoreCaptureTests` ran the SwiftUI client on iOS 27.2 simulators. The isolated loopback host displayed the English or Simplified Chinese Removent connection guide using the RVP encoder and transport. The tests paired, received frames, typed, disconnected and opened Settings. The MP4 contains excerpts of the iPad run. Capture receipts identify each source XCTest attachment, image size, orientation and SHA-256. Raw captures are under the version directory's `work/` folder. The reviewer can use a standard desktop host. See the field guide for Apple's physical-device video instructions when a submission requires hardware.

Run the checks from the repository root.

```sh
rtk proxy python3 scripts/release/ios_store_materials.py --templates-only
rtk proxy python3 scripts/release/ios_store_materials.py --check
rtk proxy python3 scripts/release/ios_store_materials.py --package --private-config userdata/release/ios-review.private.json
```

The first command checks tracked copy against the app version, field limits, privacy manifest and dependency evidence. Full validation and packaging use local evidence under `dist/app-store-ios/<version>-<build>/`. These files and the mode-0600 review contact configuration are Git-ignored. For a new candidate, capture the two store tests per device on a clean simulator with the loopback protocol host, keep the iPad screen recording, and export the original attachments with `xcrun xcresulttool export attachments`. Refresh the capture receipts and readiness report for that candidate before packaging. Prior archives remain in their original directories.

## Archive and export with Xcode

Use the signed-in Xcode account and the project's automatic signing team. Run the following from the repository root. The export keeps the build number and writes the IPA locally. Xcode can sign the archive with Apple Development and re-sign the App Store export with a cloud-managed distribution certificate. The verified export uses team `PB8H83VL3Z`, Production CloudKit, production push and the Removent Keychain group. [Apple cloud-managed signing](https://developer.apple.com/help/account/certificates/cloud-managed-certificates/)

```sh
stage=dist/app-store-ios/0.2.0-1/distribution
mkdir -p "$stage"
xcodebuild archive -allowProvisioningUpdates \
  -project apps/mobile/RemoventMobile.xcodeproj -scheme RemoventMobile \
  -configuration Release -destination 'generic/platform=iOS' \
  -archivePath "$stage/RemoventMobile.xcarchive"
xcodebuild -exportArchive -allowProvisioningUpdates \
  -archivePath "$stage/RemoventMobile.xcarchive" \
  -exportOptionsPlist apps/mobile/ExportOptionsAppStore.plist \
  -exportPath "$stage/app-store"
python3 scripts/release/verify_ios_store_export.py "$stage/app-store"
```

The publisher uploaded this candidate through Xcode Organizer. The CloudKit schema check and device-to-device validation are recorded in [the compliance worksheet](compliance.md).

## Submission status

Apple processed the publisher’s Xcode upload of 0.2.0 (1). The build is attached to the [Removent store version](https://appstoreconnect.apple.com/apps/6844606102/distribution/ios/version/inflight). Both storefront languages have descriptions, support and privacy URLs, and five native screenshots for each of the three display sizes. The reviewer notes, contact fields and private iPad recording are saved. The initial price is free, with manual release in 174 storefronts. Connect lists China mainland as available when the app is released and France as unavailable. Both mainland compliance declarations are valid. [Storefront availability](https://appstoreconnect.apple.com/apps/6844606102/distribution/pricing/availability)

On 9 December 2026 (Singapore time), Apple received iOS version 0.2.0, build 1 for review and marked it **Waiting for Review**. The published privacy label is Data Not Collected. The saved age rating is 4+ with regional variations, and the publisher confirmed the content rights declaration. The release owner can find the submission receipt in the local readiness report.

On the same date, Apple received build 1 for **TestFlight Beta App Review** in the external group **Removent Public Beta**. The group accepts all compatible testers once Apple approves the build. Automatic notification is enabled. English and Simplified Chinese descriptions and test instructions are saved, with feedback sent to `removent@support.alkinum.com`. The public invitation page confirmed that new testers could not join while the first build was waiting for Beta App Review. [Public TestFlight invitation](https://testflight.apple.com/join/sPRg8aTE)

The [readiness report](../../../dist/app-store-ios/0.2.0-1/readiness.json) records the latest verified release state. Two historical dependency notices are documented in [the license audit](license-notice-audit.json).
