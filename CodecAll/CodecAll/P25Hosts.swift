//
//  P25Hosts.swift
//  CodecAll
//
//  P25 reflector numbers to hosts. A P25Reflector carries one talkgroup
//  and is reached only by host and port, so the number alone selects
//  nothing; editing it looks the host up here. The list is Pi-Star's
//  (https://www.pistar.uk/downloads/P25_Hosts.txt, lines "number<TAB>host
//  <TAB>port", # comments), fetched once per run.
//

import Foundation

private let hostLog = MyLogger(logger: "P25Hosts")

/// Main queue only (like RadioIDDirectory).
final class P25Hosts {
	static let shared = P25Hosts()
	static let listURL = URL(string: "https://www.pistar.uk/downloads/P25_Hosts.txt")!

	struct Host: Equatable {
		let host: String
		let port: Int
	}

	private var hosts: [Int: Host]?
	private var waiting: [([Int: Host]?) -> Void] = []

	private init() {}

	/// Calls done on the main queue with the reflector's host, or nil if it
	/// is not in the list (or the list could not be fetched).
	func lookup(_ reflector: Int, done: @escaping (Host?) -> Void) {
		if let hosts {
			done(hosts[reflector])
			return
		}
		waiting.append { done($0?[reflector]) }
		guard waiting.count == 1 else { return }
		URLSession.shared.dataTask(with: Self.listURL) { data, response, error in
			let status = (response as? HTTPURLResponse)?.statusCode ?? 0
			let list = status == 200 ? data.map(Self.parse) : nil
			DispatchQueue.main.async {
				if let list, !list.isEmpty {
					hostLog.fine("\(list.count) P25 reflectors listed")
					self.hosts = list
				} else {
					hostLog.warning("P25 host list not fetched: \(error?.localizedDescription ?? "HTTP \(status)")")
				}
				let calls = self.waiting
				self.waiting = []
				for done in calls {
					done(list)
				}
			}
		}.resume()
	}

	private static func parse(_ data: Data) -> [Int: Host] {
		var out: [Int: Host] = [:]
		for line in String(decoding: data, as: UTF8.self).split(whereSeparator: \.isNewline) {
			guard !line.hasPrefix("#") else { continue }
			let f = line.split(whereSeparator: { $0 == "\t" || $0 == " " })
			guard f.count >= 3, let n = Int(f[0]), let port = Int(f[2]) else { continue }
			out[n] = Host(host: String(f[1]), port: port)
		}
		return out
	}
}
