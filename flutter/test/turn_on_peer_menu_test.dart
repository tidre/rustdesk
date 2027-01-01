import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_hbb/common.dart';
import 'package:flutter_hbb/common/widgets/peer_card.dart';
import 'package:flutter_hbb/consts.dart';
import 'package:flutter_hbb/generated_bridge.dart';
import 'package:flutter_hbb/models/peer_model.dart';
import 'package:flutter_hbb/models/platform_model.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:provider/provider.dart';

class _Binding extends Fake implements RustdeskImpl {
  final options = <String, String>{};
  final asked = <String>[];
  late Completer<String> answer;

  @override
  String translate(
          {required String name, required String locale, dynamic hint}) =>
      name;

  @override
  String getLocalFlutterOption({required String k, dynamic hint}) => '';

  @override
  String mainGetLocalOption({required String key, dynamic hint}) => '';

  @override
  String mainGetBuildinOption({required String key, dynamic hint}) => '';

  @override
  Future<List<String>> mainGetFav({dynamic hint}) async => [];

  @override
  Future<bool> mainPeerHasPassword({required String id, dynamic hint}) async =>
      false;

  @override
  Future<String> mainGetPeerOption(
          {required String id, required String key, dynamic hint}) async =>
      options[key] ?? '';

  @override
  Future<String> mainTurnOnPeer({required String id, dynamic hint}) {
    asked.add(id);
    return (answer = Completer()).future;
  }
}

void main() {
  const id = '300000003';
  final turnOn = find.text('Turn on computer');
  late _Binding binding;

  setUpAll(() async {
    isTest = true;
    platformFFI.setBindingForTesting(_Binding());
    await initGlobalFFI();
  });
  setUp(() => platformFFI.setBindingForTesting(binding = _Binding()));

  Future<void> openMenu(WidgetTester tester) async {
    await tester.pumpWidget(MaterialApp(
      navigatorKey: globalKey,
      home: Scaffold(
        body: ChangeNotifierProvider.value(
          value: gFFI.peerTabModel,
          child: RecentPeerCard(peer: Peer.fromJson({'id': id})),
        ),
      ),
    ));
    await tester.tap(find.byIcon(Icons.more_vert));
    await tester.pumpAndSettle();
  }

  testWidgets('offered only for a computer that allows it', (tester) async {
    await openMenu(tester);
    expect(find.text('Rename'), findsOneWidget);
    expect(turnOn, findsNothing);
  });

  for (final error in ['', 'wake-on-lan-no-neighbor-tip']) {
    testWidgets('tells how it went: "$error"', (tester) async {
      binding.options[kOptionWakeMac] = '00:0a:0b:0c:0d:0e';
      await openMenu(tester);
      await tester.tap(turnOn);
      await tester.pump(const Duration(seconds: 1));
      expect(binding.asked, [id]);
      expect(find.text('Waiting'), findsOneWidget);

      binding.answer.complete(error);
      await tester.pumpAndSettle();
      expect(find.text('Waiting'), findsNothing);
      expect(find.text(error.isEmpty ? 'wake-on-lan-sent-tip' : error),
          findsOneWidget);
      gFFI.dialogManager.dismissAll();
      await tester.pumpAndSettle();
    });
  }

  testWidgets('says nothing once canceled', (tester) async {
    binding.options[kOptionWakeMac] = '00:0a:0b:0c:0d:0e';
    await openMenu(tester);
    await tester.tap(turnOn);
    await tester.pump(const Duration(seconds: 1));
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    binding.answer.complete('');
    await tester.pumpAndSettle();
    expect(find.byType(CustomAlertDialog), findsNothing);
  });
}
