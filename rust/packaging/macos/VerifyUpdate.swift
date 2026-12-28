// Fail packaging before upload if the signing service used a different key.
import CryptoKit
import Foundation

let args = CommandLine.arguments
guard args.count == 4, let key = Data(base64Encoded: args[1]),
      let signature = Data(base64Encoded: args[2]) else { exit(1) }
let publicKey = try Curve25519.Signing.PublicKey(rawRepresentation: key)
let archive = try Data(contentsOf: URL(fileURLWithPath: args[3]), options: .mappedIfSafe)
guard publicKey.isValidSignature(signature, for: archive) else {
    FileHandle.standardError.write(Data("Update signature does not match NiceGit's public key.\n".utf8))
    exit(1)
}
