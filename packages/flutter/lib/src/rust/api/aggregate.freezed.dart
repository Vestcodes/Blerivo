// GENERATED CODE - DO NOT MODIFY BY HAND
// coverage:ignore-file
// ignore_for_file: type=lint, type=warning, deprecated_member_use, deprecated_member_use_from_same_package
// ignore_for_file: unused_element, deprecated_member_use, deprecated_member_use_from_same_package, use_function_type_syntax_for_parameters, unnecessary_const, avoid_init_to_null, invalid_override_different_default_values_named, prefer_expression_function_bodies, annotate_overrides, invalid_annotation_target, unnecessary_question_mark

part of 'aggregate.dart';

// **************************************************************************
// FreezedGenerator
// **************************************************************************

// GENERATED CODE - DO NOT MODIFY BY HAND
// dart format off
T _$identity<T>(T value) => value;
/// @nodoc
mixin _$MergeError {

 String get source; int get startUnixSeconds; int get endUnixSeconds;



@override
bool operator ==(Object other) {
  final _this = this as MergeError;
  return identical(this, other) || (other.runtimeType == runtimeType&&other is MergeError&&(identical(other.source, _this.source) || other.source == _this.source)&&(identical(other.startUnixSeconds, _this.startUnixSeconds) || other.startUnixSeconds == _this.startUnixSeconds)&&(identical(other.endUnixSeconds, _this.endUnixSeconds) || other.endUnixSeconds == _this.endUnixSeconds));
}


@override
int get hashCode {
  final _this = this as MergeError;
  return Object.hash(runtimeType,_this.source,_this.startUnixSeconds,_this.endUnixSeconds);
}

@override
String toString() {
  final _this = this as MergeError;
  return 'MergeError(source: ${_this.source}, startUnixSeconds: ${_this.startUnixSeconds}, endUnixSeconds: ${_this.endUnixSeconds})';
}


}




/// Adds pattern-matching-related methods to [MergeError].
extension MergeErrorPatterns on MergeError {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( MergeError_ReversedSample value)?  reversedSample,required TResult orElse(),}){
final _that = this;
switch (_that) {
case MergeError_ReversedSample() when reversedSample != null:
return reversedSample(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( MergeError_ReversedSample value)  reversedSample,}){
final _that = this;
switch (_that) {
case MergeError_ReversedSample():
return reversedSample(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( MergeError_ReversedSample value)?  reversedSample,}){
final _that = this;
switch (_that) {
case MergeError_ReversedSample() when reversedSample != null:
return reversedSample(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( String source,  int startUnixSeconds,  int endUnixSeconds)?  reversedSample,required TResult orElse(),}) {final _that = this;
switch (_that) {
case MergeError_ReversedSample() when reversedSample != null:
return reversedSample(_that.source,_that.startUnixSeconds,_that.endUnixSeconds);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( String source,  int startUnixSeconds,  int endUnixSeconds)  reversedSample,}) {final _that = this;
switch (_that) {
case MergeError_ReversedSample():
return reversedSample(_that.source,_that.startUnixSeconds,_that.endUnixSeconds);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( String source,  int startUnixSeconds,  int endUnixSeconds)?  reversedSample,}) {final _that = this;
switch (_that) {
case MergeError_ReversedSample() when reversedSample != null:
return reversedSample(_that.source,_that.startUnixSeconds,_that.endUnixSeconds);case _:
  return null;

}
}

}

/// @nodoc


class MergeError_ReversedSample extends MergeError {
  const MergeError_ReversedSample({required this.source, required this.startUnixSeconds, required this.endUnixSeconds}): super._();
  

@override final  String source;
@override final  int startUnixSeconds;
@override final  int endUnixSeconds;




@override
bool operator ==(Object other) {
    return identical(this, other) || (other.runtimeType == runtimeType&&other is MergeError_ReversedSample&&(identical(other.source, source) || other.source == source)&&(identical(other.startUnixSeconds, startUnixSeconds) || other.startUnixSeconds == startUnixSeconds)&&(identical(other.endUnixSeconds, endUnixSeconds) || other.endUnixSeconds == endUnixSeconds));
}


@override
int get hashCode {
    return Object.hash(runtimeType,source,startUnixSeconds,endUnixSeconds);
}

@override
String toString() {
    return 'MergeError.reversedSample(source: $source, startUnixSeconds: $startUnixSeconds, endUnixSeconds: $endUnixSeconds)';
}


}




// dart format on
