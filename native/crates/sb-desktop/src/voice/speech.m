// Main queue only, except the audio tap which owns just its request.
#import <Speech/Speech.h>
#import <AVFoundation/AVFoundation.h>

@interface SBLocalVoice : NSObject <AVSpeechSynthesizerDelegate>
@end

Class SBVoiceClass(void) { return SBLocalVoice.class; }

@implementation SBLocalVoice
static NSUInteger turn, revision;
static NSString *state;
static SFSpeechRecognizer *recognizer;
static SFSpeechAudioBufferRecognitionRequest *request;
static SFSpeechRecognitionTask *task;
static AVAudioEngine *engine;
static BOOL tapped;
static id observer;
static AVSpeechSynthesizer *speaker;
static SBLocalVoice *delegate;

+ (void)quiet {
    if (observer) [NSNotificationCenter.defaultCenter removeObserver:observer];
    observer = nil;
    [engine stop];
    if (tapped) [engine.inputNode removeTapOnBus:0];
    tapped = NO;
    [request endAudio];
    engine = nil;
    request = nil;
}

+ (void)stop {
    ++turn;
    [self quiet];
    [task cancel];
    task = nil;
    recognizer = nil;
    speaker.delegate = nil;
    [speaker stopSpeakingAtBoundary:AVSpeechBoundaryImmediate];
    speaker = nil;
    state = nil;
}

+ (void)finish:(NSString *)value {
    [self stop];
    state = value;
}

+ (const char *)poll { return state.UTF8String; }

+ (void)record {
    if (@available(macOS 10.15, *)) {
        recognizer = [[SFSpeechRecognizer alloc] initWithLocale:[NSLocale localeWithLocaleIdentifier:@"en-US"]];
        if (!recognizer.supportsOnDeviceRecognition || !recognizer.available) {
            [self finish:@"EOn-device English speech recognition is unavailable. You can still type."];
            return;
        }
        NSUInteger current = turn;
        @try {
            engine = [AVAudioEngine new];
            AVAudioInputNode *input = engine.inputNode;
            AVAudioFormat *format = [input outputFormatForBus:0];
            if (!format.channelCount || !format.sampleRate) {
                [self finish:@"EConnect a microphone and try again."];
                return;
            }
            request = [SFSpeechAudioBufferRecognitionRequest new];
            request.requiresOnDeviceRecognition = YES;
            request.shouldReportPartialResults = YES;
            SFSpeechAudioBufferRecognitionRequest *sink = request;
            [input installTapOnBus:0 bufferSize:1024 format:format block:^(AVAudioPCMBuffer *buffer, AVAudioTime *time) {
                [sink appendAudioPCMBuffer:buffer];
            }];
            tapped = YES;
            [engine prepare];
            if (![engine startAndReturnError:nil]) {
                [self finish:@"ECheck your microphone and try again."];
                return;
            }
            observer = [NSNotificationCenter.defaultCenter addObserverForName:AVAudioEngineConfigurationChangeNotification
                object:engine queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
                    if (turn == current) [self finish:@"EThe microphone changed. Press Talk to use it."];
                }];
            task = [recognizer recognitionTaskWithRequest:request resultHandler:^(SFSpeechRecognitionResult *r, NSError *error) {
                dispatch_async(dispatch_get_main_queue(), ^{
                    if (turn != current) return;
                    NSString *text = r.bestTranscription.formattedString;
                    if (error || (r.isFinal && !text.length)) {
                        [self finish:@"EI didn’t catch that. Press Talk to try again."];
                    } else if (r.isFinal) {
                        [self finish:[@"R" stringByAppendingString:text]];
                    } else if (request && text.length) {
                        NSUInteger part = ++revision;
                        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 1600 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{
                            if (turn == current && part == revision) {
                                [self quiet];
                                state = @"P";
                                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
                                    if (turn == current) [self finish:@"EI didn’t catch that. Press Talk to try again."];
                                });
                            }
                        });
                    }
                });
            }];
        } @catch (NSException *exception) {
            [self finish:@"ECheck your microphone and try again."];
        }
    } else {
        [self finish:@"EThis Mac can’t recognize speech on device. You can still type."];
    }
}

+ (void)listen {
    [self stop];
    NSUInteger current = turn;
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio completionHandler:^(BOOL ok) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (turn != current) return;
            if (!ok) {
                [self finish:@"EAllow microphone access in System Settings or type instead."];
                return;
            }
            [SFSpeechRecognizer requestAuthorization:^(SFSpeechRecognizerAuthorizationStatus status) {
                dispatch_async(dispatch_get_main_queue(), ^{
                    if (turn != current) return;
                    if (status == SFSpeechRecognizerAuthorizationStatusAuthorized) [self record];
                    else [self finish:@"EAllow speech recognition in System Settings or type instead."];
                });
            }];
        });
    }];
}

+ (void)speak:(const char *)utf8 {
    [self stop];
    AVSpeechSynthesisVoice *voice = [AVSpeechSynthesisVoice voiceWithLanguage:@"en-US"];
    if (!voice) {
        [self finish:@"ENo English voice is available. You can still type."];
        return;
    }
    AVSpeechUtterance *line = [AVSpeechUtterance speechUtteranceWithString:[NSString stringWithUTF8String:utf8]];
    line.voice = voice;
    delegate = [SBLocalVoice new];
    speaker = [AVSpeechSynthesizer new];
    speaker.delegate = delegate;
    [speaker speakUtterance:line];
}

- (void)speechSynthesizer:(AVSpeechSynthesizer *)s didCancelSpeechUtterance:(AVSpeechUtterance *)u {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (s == speaker) [SBLocalVoice finish:@"EPlayback stopped. Press Talk to start again."];
    });
}

- (void)speechSynthesizer:(AVSpeechSynthesizer *)s didFinishSpeechUtterance:(AVSpeechUtterance *)u {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (s == speaker) [SBLocalVoice finish:@"D"];
    });
}
@end
