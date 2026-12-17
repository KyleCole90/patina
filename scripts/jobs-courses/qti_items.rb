# Exercise the native QTI 2 path without running a 1.x migration executable.
raise unless Rails.env.test?
Dir.mktmpdir do |dir|
  manifest = File.join(dir, "imsmanifest.xml")
  ["choiceInteraction", "extendedTextInteraction"].product([[], ["B"], ["A", "B"]]).each do |type, correct|
    next if type == "choiceInteraction" && correct.empty?
    answer = correct.map { |id| "<value>#{id}</value>" }.join
    response = correct.empty? ? "" : "<correctResponse>#{answer}</correctResponse>"
    choices = if type == "choiceInteraction"
                '<simpleChoice identifier="A">Apple</simpleChoice><simpleChoice identifier="B">Banana</simpleChoice>'
              else
                ""
              end
    xml = <<~XML
      <assessmentItem xmlns="http://www.imsglobal.org/xsd/imsqti_v2p1" identifier="fruit:1" title="Fruit" adaptive="false" timeDependent="false">
        <responseDeclaration identifier="RESPONSE" cardinality="#{correct.length > 1 ? "multiple" : "single"}" baseType="#{type == "choiceInteraction" ? "identifier" : "string"}">
          #{response}
        </responseDeclaration>
        <itemBody><p>Which fruit?</p><#{type} responseIdentifier="RESPONSE">#{choices}</#{type}></itemBody>
      </assessmentItem>
    XML
    File.write(File.join(dir, "item.xml"), xml)
    File.write(manifest, <<~XML)
      <manifest xmlns:qti="http://www.imsglobal.org/xsd/imsqti_v2p1">
        <resources><resource type="imsqti_item_xmlv2p1" identifier="fruit" href="item.xml">
          <metadata><qti:qtiMetadata><qti:interactionType>#{type}</qti:interactionType></qti:qtiMetadata></metadata>
          <file href="item.xml"/>
        </resource></resources>
      </manifest>
    XML
    raise unless Qti::Converter.is_qti_2(manifest)
    questions = Qti.convert_questions(manifest)
    raise unless questions.length == 1
    puts "ITEM #{[File.read(manifest), xml, questions].to_json}"
  end
end
