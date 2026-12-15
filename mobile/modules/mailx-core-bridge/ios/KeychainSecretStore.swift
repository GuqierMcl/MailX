import Foundation
import MailxMobileFfi
import Security

private let keychainService: String = {
  if let bundleId = Bundle.main.bundleIdentifier, !bundleId.isEmpty {
    return "\(bundleId).secrets"
  }
  return "com.mailxapp.mobile.secrets"
}()

private func mapKeychainStatus(_ status: OSStatus) -> Int32 {
  switch status {
  case errSecSuccess, errSecItemNotFound:
    return 0
  case errSecInteractionNotAllowed, errSecAuthFailed, errSecUserCanceled:
    return 1 // Locked
  case errSecMissingEntitlement:
    return 2 // Unavailable
  default:
    return 3 // Failed
  }
}

private func baseQuery(for key: String) -> [String: Any] {
  [
    kSecClass as String: kSecClassGenericPassword,
    kSecAttrService as String: keychainService,
    kSecAttrAccount as String: key,
  ]
}

internal let mailxKeychainGet: MailxSecretGetCallback = { keyPtr, outValuePtr in
  guard let keyPtr, let outValuePtr else { return 3 }
  outValuePtr.pointee = nil
  let key = String(cString: keyPtr)
  var query = baseQuery(for: key)
  query[kSecReturnData as String] = true
  query[kSecMatchLimit as String] = kSecMatchLimitOne

  var result: AnyObject?
  let status = SecItemCopyMatching(query as CFDictionary, &result)
  if status == errSecItemNotFound {
    outValuePtr.pointee = nil
    return 0
  }
  guard status == errSecSuccess else {
    return mapKeychainStatus(status)
  }
  guard let data = result as? Data, let value = String(data: data, encoding: .utf8) else {
    return 3
  }
  guard let duplicated = strdup(value) else {
    return 3
  }
  outValuePtr.pointee = duplicated
  return 0
}

internal let mailxKeychainSet: MailxSecretSetCallback = { keyPtr, valuePtr in
  guard let keyPtr, let valuePtr else { return 3 }
  let key = String(cString: keyPtr)
  let value = String(cString: valuePtr)
  guard let data = value.data(using: .utf8) else { return 3 }

  let query = baseQuery(for: key)
  let attributesToUpdate: [String: Any] = [
    kSecValueData as String: data,
    kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
  ]

  let updateStatus = SecItemUpdate(query as CFDictionary, attributesToUpdate as CFDictionary)
  if updateStatus == errSecSuccess {
    return 0
  }
  if updateStatus != errSecItemNotFound {
    return mapKeychainStatus(updateStatus)
  }

  var addQuery = query
  addQuery[kSecValueData as String] = data
  addQuery[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
  let addStatus = SecItemAdd(addQuery as CFDictionary, nil)
  return mapKeychainStatus(addStatus)
}

internal let mailxKeychainDelete: MailxSecretDeleteCallback = { keyPtr in
  guard let keyPtr else { return 3 }
  let key = String(cString: keyPtr)
  let query = baseQuery(for: key)
  let status = SecItemDelete(query as CFDictionary)
  return mapKeychainStatus(status)
}

internal let mailxKeychainFreeString: MailxHostStringFreeCallback = { ptr in
  if let ptr {
    free(ptr)
  }
}
