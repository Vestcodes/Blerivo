import 'dart:io';

import 'package:blerivo/blerivo.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart';
import 'package:flutter_test/flutter_test.dart';

const _libraryFromEnvironment = 'BLERIVO_FLUTTER_LIBRARY';

Sample _steps(int start, int end, int steps) => Sample(
  startUnixSeconds: start,
  endUnixSeconds: end,
  measurement: Measurement.stepCount(steps: steps),
);

void main() {
  setUpAll(() async {
    final path = Platform.environment[_libraryFromEnvironment]!;
    await RustLib.init(externalLibrary: ExternalLibrary.open(path));
  });

  test('keeps the uncovered share of a lower-priority step bucket', () async {
    final merged = await merge(
      sourcesByPriority: [
        SourceSamples(source: 'watch', samples: [_steps(0, 300, 50)]),
        SourceSamples(source: 'health-connect', samples: [_steps(0, 3600, 600)]),
      ],
    );

    expect(
      merged,
      equals([
        MergedSample(source: 'watch', sample: _steps(0, 300, 50)),
        MergedSample(source: 'health-connect', sample: _steps(300, 3600, 550)),
      ]),
    );
  });

  test('throws a typed error for a sample that ends before it starts', () {
    expect(
      merge(
        sourcesByPriority: [
          SourceSamples(source: 'apple-health', samples: [_steps(300, 0, 1)]),
        ],
      ),
      throwsA(isA<MergeError_ReversedSample>()),
    );
  });

  test('identifies a moyoung watch from its FEEA service data', () {
    final moyoung = ServiceData(
      uuid: 0xFEEA,
      data: Uint8List.fromList([0x4D, 0x4F, 0x59, 0x01, 0x02]),
    );

    expect(identify(serviceData: [moyoung]), Protocol.moyoungV2);
  });
}
